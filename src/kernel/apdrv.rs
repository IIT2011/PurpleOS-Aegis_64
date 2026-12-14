use crate::mm::pmm::{alloc_frames, PAGE_SIZE};
use crate::sync::Spinlock;

pub const APDRV_MAGIC: &[u8; 8] = b"APDRV100";
pub const APDRV_VERSION: u32 = 3;
pub const APDRV_TYPE_AEGISMOD: &[u8; 8] = b"AEGISMOD";

pub const APDRV_MAX_NAME: usize = 32;
pub const APDRV_MAX_DESC: usize = 64;
pub const APDRV_MAX_AUTHOR: usize = 32;
pub const APDRV_MAX_MODULES: usize = 32;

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
pub const APDRV_ABI_MAJOR: u32 = 2;
pub const APDRV_CAP_DMA_COHERENT: u32 = 1 << 0;
pub const APDRV_CAP_PCI: u32 = 1 << 1;
pub const APDRV_CAP_MMIO: u32 = 1 << 2;
pub const APDRV_CAP_NET_EXPORTS: u32 = 1 << 3;
pub const APDRV_CAPS_SUPPORTED: u32 = APDRV_CAP_DMA_COHERENT
    | APDRV_CAP_PCI
    | APDRV_CAP_MMIO
    | APDRV_CAP_NET_EXPORTS;

fn apdrv_crc32(image: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for (index, &byte) in image.iter().enumerate() {
        let value = if (APDRV_CHECKSUM_OFFSET..APDRV_CHECKSUM_OFFSET + 4).contains(&index) {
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
        }
    }
}

static MODULE_REGISTRY: Spinlock<[LoadedModule; APDRV_MAX_MODULES]> = Spinlock::new([
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
    LoadedModule::empty(),
]);


#[derive(Copy, Clone, PartialEq, Eq)]
pub enum DriverCondition {
    Core,
    Category(crate::drivers::purple_detect::DeviceCategory),
    PciDevice(u16, u16),
}

pub struct ApdrvBundleDriver {
    pub name: &'static str,
    pub filename: &'static str,
    pub condition: DriverCondition,
    pub description: &'static str,
}

pub static APDRV_BUNDLE: &[ApdrvBundleDriver] = &[
    ApdrvBundleDriver {
        name: "cpu",
        filename: "cpu.apdrv",
        condition: DriverCondition::Core,
        description: "Unified CPU, SMP Multi-Core & APIC Subsystem",
    },
    ApdrvBundleDriver {
        name: "ram",
        filename: "ram.apdrv",
        condition: DriverCondition::Core,
        description: "Unified Memory Management (PMM, VMM, Dynamic Heap)",
    },
    ApdrvBundleDriver {
        name: "filesystems",
        filename: "filesystems.apdrv",
        condition: DriverCondition::Core,
        description: "Unified Filesystem Subsystem (PurpleFS, FAT, Ext4, ISO9660, RAMFS)",
    },
    ApdrvBundleDriver {
        name: "storage",
        filename: "storage.apdrv",
        condition: DriverCondition::Category(
            crate::drivers::purple_detect::DeviceCategory::Storage,
        ),
        description: "Unified Block Storage Driver (AHCI SATA, NVMe, ATA, SDXC)",
    },
    ApdrvBundleDriver {
        name: "input",
        filename: "input.apdrv",
        condition: DriverCondition::Category(crate::drivers::purple_detect::DeviceCategory::Input),
        description: "Unified Human Interface Device Driver (PS/2 & USB HID)",
    },
    ApdrvBundleDriver {
        name: "gpu",
        filename: "gpu.apdrv",
        condition: DriverCondition::Category(
            crate::drivers::purple_detect::DeviceCategory::Display,
        ),
        description: "Unified GPU Driver Stack (Bochs VBE 2D, igd, radeongd, nvgd 3D)",
    },
    ApdrvBundleDriver {
        name: "network",
        filename: "network.apdrv",
        condition: DriverCondition::Category(
            crate::drivers::purple_detect::DeviceCategory::Network,
        ),
        description: "Unified Network Driver (Intel E1000, RTL8139, TCP/IP L2)",
    },
    ApdrvBundleDriver {
        name: "audio",
        filename: "audio.apdrv",
        condition: DriverCondition::Category(crate::drivers::purple_detect::DeviceCategory::Audio),
        description: "Unified HD Audio Driver and PCM Streaming Pipeline",
    },
    ApdrvBundleDriver {
        name: "usb",
        filename: "usb.apdrv",
        condition: DriverCondition::Category(crate::drivers::purple_detect::DeviceCategory::Bus),
        description: "Unified USB 3.0 / 2.0 Host Controller Subsystem",
    },
    ApdrvBundleDriver {
        // Genuine independently built hardware driver (ABI v2): the
        // 8254x implementation lives in drivers-modules/e1000 and is
        // staged as /System/Drivers/e1000.apdrv; the kernel contains
        // no e1000 code. Probe filters the supported device IDs.
        name: "e1000",
        filename: "e1000.apdrv",
        condition: DriverCondition::Category(
            crate::drivers::purple_detect::DeviceCategory::Network,
        ),
        description: "Intel 8254x Gigabit Ethernet (dynamic APDRV module)",
    },
];

impl ApdrvBundleDriver {
    fn source(&self) -> alloc::string::String {
        // Driver bundles are no longer compiled into the kernel; they
        // are staged on the system volume and loaded dynamically at boot.
        alloc::format!("/System/Drivers/{}", self.filename)
    }

    fn load_image(&self, image: &[u8], source: &str) -> Result<bool, &'static str> {
        if self.name == "gpu" && image.starts_with(b"APDRVGPU") {
            return load_gpu_bundle(image, source);
        }
        load_binary(image, Some(source)).map(|_| true)
    }

    fn load(&self, source: &str) -> Result<bool, &'static str> {
        let max_size = if self.name == "gpu" { 256 * 1024 } else { 8192 };
        let size = crate::fs::vfs::file_size(source)?;
        if size == 0 || size > max_size {
            return Err("Invalid boot module size");
        }
        let mut image = alloc::vec![0u8; size];
        if crate::fs::vfs::read(source, &mut image)? != size {
            return Err("Could not read the complete boot module");
        }
        self.load_image(&image, source)
    }
}

/// The category contains two complete APDRV images. The normal module loader
/// authenticates each matching member before it can execute.
fn load_gpu_bundle(image: &[u8], source: &str) -> Result<bool, &'static str> {
    let lengths = image.get(8..16).ok_or("Truncated GPU bundle header")?;
    let intel_len = u32::from_le_bytes(lengths[..4].try_into().unwrap()) as usize;
    let amd_len = u32::from_le_bytes(lengths[4..].try_into().unwrap()) as usize;
    let payload = &image[16..];
    if payload.len() > 256 * 1024 - 16 || intel_len.checked_add(amd_len) != Some(payload.len()) {
        return Err("Invalid GPU bundle size");
    }
    let (intel, amd) = payload.split_at(intel_len);
    let members = [
        (intel, b"igd".as_slice(), 0x8086),
        (amd, b"amdrdn".as_slice(), 0x1002),
    ];
    let mut matched = [false; 2];
    for (index, &(member, name, vendor)) in members.iter().enumerate() {
        if member.len() < core::mem::size_of::<ApdrvHeader>() {
            return Err("Truncated GPU bundle member");
        }
        let header = unsafe { core::ptr::read_unaligned(member.as_ptr().cast::<ApdrvHeader>()) };
        if &header.magic != APDRV_MAGIC
            || !header.name.starts_with(name)
            || header.name[name.len()] != 0
            || header.target_vendor != vendor
        {
            return Err("Invalid GPU bundle member");
        }
        crate::drivers::pci::for_each_device(|device| {
            if device.class_id == 0x03
                && device.vendor_id == vendor
                && (header.target_device == 0xffff || device.device_id == header.target_device)
            {
                matched[index] = true;
            }
        });
        if matched[index] && !crate::security::aegis_detect::verify_driver("gpu", member) {
            return Err("GPU bundle member signature verification failed");
        }
    }
    for ((member, name, _), matches) in members.into_iter().zip(matched) {
        let name = core::str::from_utf8(name).unwrap_or("unknown");
        if matches {
            load_binary(member, Some(source)).map_err(|reason| {
                crate::kprintln!("APDRV: GPU member {} failed ({})", name, reason);
                reason
            })?;
        } else {
            crate::kprintln!(
                "APDRV: skipped GPU member {} from {} (no matching PCI device)",
                name,
                source
            );
        }
    }
    Ok(matched.contains(&true))
}

pub fn load_matching_drivers() -> (usize, usize) {
    let mut loaded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    crate::drivers::serial::println("APDRV: selecting boot driver packages");

    for drv in APDRV_BUNDLE.iter() {
        let source = drv.source();
        let missing = match drv.condition {
            DriverCondition::Core => None,
            DriverCondition::Category(cat) if !crate::drivers::purple_detect::has_category(cat) => {
                Some(cat.as_str())
            }
            DriverCondition::PciDevice(v, d)
                if !crate::drivers::purple_detect::has_pci_device(v, d) =>
            {
                Some("PCI device")
            }
            _ => None,
        };

        if let Some(device) = missing {
            skipped += 1;
            crate::kprintln!(
                "APDRV: skipped {} (no matching {} hardware)",
                source,
                device
            );
            continue;
        }
        match drv.load(&source) {
            Ok(true) => loaded += 1,
            Ok(false) => skipped += 1,
            Err(reason) => {
                failed += 1;
                crate::kprintln!("APDRV: failed to load {} ({})", source, reason);
            }
        }
    }

    // Hardware Auto-Binding: probe discovered PCI devices against loaded modules
    crate::drivers::pci::for_each_device(|dev| {
        probe_pci_device(dev.vendor_id, dev.device_id);
    });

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

fn load_binary(image: &[u8], source: Option<&str>) -> Result<usize, &'static str> {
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
    if abi_major != 0 && abi_major != APDRV_ABI_MAJOR {
        return Err("Incompatible driver ABI version");
    }
    let abi_caps = hdr.reserved >> 16;
    if abi_caps & !APDRV_CAPS_SUPPORTED != 0 {
        return Err("Unsupported driver capabilities");
    }

    let mod_name = core::str::from_utf8(&hdr.name)
        .unwrap_or("module")
        .trim_matches('\0');
    if !crate::security::aegis_detect::verify_driver(mod_name, image) {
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
    let mut mapped_pages = 0usize;
    for (start_addr, page_count, permissions) in ranges {
        for page in 0..page_count {
            let address = (start_addr + page * PAGE_SIZE) as u64;
            if crate::mm::vmm::map_page(pml4, address, address, permissions).is_err() {
                let default_flags = crate::mm::vmm::PAGE_PRESENT
                    | crate::mm::vmm::PAGE_WRITABLE
                    | crate::mm::vmm::PAGE_NO_EXECUTE;
                let mut restored = true;
                for rb in 0..mapped_pages {
                    let rb_addr = (base_addr + rb * PAGE_SIZE) as u64;
                    if crate::mm::vmm::map_page(pml4, rb_addr, rb_addr, default_flags).is_err() {
                        restored = false;
                    }
                }
                if restored {
                    let _ = crate::mm::pmm::free_frames(base_phys, total_pages);
                }
                return Err("Failed to enforce APDRV W^X page permissions");
            }
            mapped_pages += 1;
        }
    }

    // Function pointers
    let fn_init: Option<extern "C" fn() -> i32> = if hdr.entry_init != APDRV_ENTRY_ABSENT {
        Some(unsafe { core::mem::transmute(text_addr + hdr.entry_init as usize) })
    } else {
        None
    };

    let fn_fini: Option<extern "C" fn() -> i32> = if hdr.entry_fini != APDRV_ENTRY_ABSENT {
        Some(unsafe { core::mem::transmute(text_addr + hdr.entry_fini as usize) })
    } else {
        None
    };

    let fn_probe: Option<extern "C" fn(u32, u32) -> i32> = if hdr.entry_probe != APDRV_ENTRY_ABSENT
    {
        Some(unsafe { core::mem::transmute(text_addr + hdr.entry_probe as usize) })
    } else {
        None
    };

    let fn_ioctl: Option<extern "C" fn(u32, *mut u8) -> i32> =
        if hdr.entry_ioctl != APDRV_ENTRY_ABSENT {
            Some(unsafe { core::mem::transmute(text_addr + hdr.entry_ioctl as usize) })
        } else {
            None
        };

    // Resolve optional network exports (ABI v2): addresses in the
    // export table are offsets within the text section.
    let (mut net_send, mut net_recv, mut net_mac, mut net_ready) = (None, None, None, None);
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
            match name {
                "net_send" => {
                    net_send = Some(unsafe {
                        core::mem::transmute::<usize, extern "C" fn(*const u8, usize) -> i32>(addr)
                    })
                }
                "net_recv" => {
                    net_recv = Some(unsafe {
                        core::mem::transmute::<usize, extern "C" fn(*mut u8, usize) -> i32>(addr)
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
    }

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
                chosen_idx = Some(idx);
                break;
            }
        }
    }

    let Some(idx) = chosen_idx else {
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
            n as usize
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
    let mut mods = MODULE_REGISTRY.lock();
    for slot in mods.iter_mut() {
        if slot.state == ModuleState::Running {
            let match_vendor = slot.target_vendor == 0xFFFF || slot.target_vendor == vendor;
            let match_device = slot.target_device == 0xFFFF || slot.target_device == device;
            if match_vendor && match_device {
                if let Some(probe_fn) = slot.fn_probe {
                    if probe_fn(vendor as u32, device as u32) == 0 {
                        slot.bound_devices += 1;
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub fn insmod(name: &str) {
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
            if file_size == 0 || file_size > 512 * 1024 {
                result = Err("Module file is empty or exceeds 512 KiB limit");
            } else {
                let mut buf = alloc::vec![0u8; file_size];
                let len = fs.read_file(ino, &mut buf);
                if len == 0 {
                    result = Err("Module file could not be read");
                } else {
                    result = load_binary(&buf[..len], None).map(|_| ());
                }
            }
        }
    });

    match result {
        Ok(()) => {
            crate::drivers::serial::print("APDRV: Module '");
            crate::drivers::serial::print(name);
            crate::drivers::serial::println("' loaded successfully");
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
            crate::drivers::serial::print("0x");
            crate::drivers::serial::print_hex(slot.base_addr as u64);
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
                let fini = slot.fn_fini;
                let base = slot.base_addr;
                let pages = slot.total_pages;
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
            return Err("Module fini() refused unload");
        }
    }

    let k_pml4 = crate::mm::vmm::get_kernel_pml4();
    if base_addr != 0 && total_pages > 0 {
        for p in 0..total_pages {
            let addr = (base_addr as u64) + (p as u64 * 4096);
            let _ = crate::mm::vmm::map_page(
                k_pml4,
                addr,
                addr,
                crate::mm::vmm::PAGE_PRESENT | crate::mm::vmm::PAGE_WRITABLE,
            );
        }
        let _ = crate::mm::pmm::free_frames(base_addr, total_pages);
    }

    let mut reg = MODULE_REGISTRY.lock();
    reg[slot_idx] = LoadedModule::empty();
    crate::kprintln!("APDRV: unloaded module {}", clean);
    Ok(())
}
