use crate::drivers::serial;
#[cfg(target_arch = "x86_64")]
use crate::drivers::video;
use crate::sync::Spinlock;

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum DeviceCategory {
    Storage = 0,
    Filesystem = 1,
    Input = 2,
    Display = 3,
    Audio = 4,
    Network = 5,
    Serial = 6,
    Timer = 7,
    Interrupt = 8,
    Bridge = 9,
    Bus = 10,
    Unknown = 11,
}

impl DeviceCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeviceCategory::Storage => "STORAGE",
            DeviceCategory::Filesystem => "FILESYSTEM",
            DeviceCategory::Input => "INPUT",
            DeviceCategory::Display => "DISPLAY",
            DeviceCategory::Audio => "AUDIO",
            DeviceCategory::Network => "NETWORK",
            DeviceCategory::Serial => "SERIAL",
            DeviceCategory::Timer => "TIMER",
            DeviceCategory::Interrupt => "INTERRUPT",
            DeviceCategory::Bridge => "BRIDGE",
            DeviceCategory::Bus => "BUS",
            DeviceCategory::Unknown => "UNKNOWN",
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum DeviceState {
    Discovered,
    Active,
    Supported,
    Unsupported,
}

impl DeviceState {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeviceState::Discovered => "DISCOVERED",
            DeviceState::Active => "ACTIVE",
            DeviceState::Supported => "SUPPORTED",
            DeviceState::Unsupported => "UNSUPPORTED",
        }
    }
}

#[derive(Copy, Clone)]
pub struct PurpleDevice {
    pub id: u32,
    pub category: DeviceCategory,
    pub state: DeviceState,
    pub name: [u8; 16],
    pub vendor: [u8; 24],
    pub model: [u8; 32],
    pub bus: [u8; 8],
    pub address: u64,
    pub irq: u8,
}

impl PurpleDevice {
    pub const fn empty() -> Self {
        Self {
            id: 0,
            category: DeviceCategory::Unknown,
            state: DeviceState::Discovered,
            name: [0; 16],
            vendor: [0; 24],
            model: [0; 32],
            bus: [0; 8],
            address: 0,
            irq: 0,
        }
    }
}

const MAX_DEVICES: usize = 64;

struct PurpleRegistry {
    devices: [PurpleDevice; MAX_DEVICES],
    count: usize,
    next_id: u32,
}

static REGISTRY: Spinlock<PurpleRegistry> = Spinlock::new(PurpleRegistry {
    devices: [PurpleDevice::empty(); MAX_DEVICES],
    count: 0,
    next_id: 1,
});

fn copy_slice(dst: &mut [u8], src: &str) {
    let bytes = src.as_bytes();
    let len = bytes.len().min(dst.len() - 1);
    dst[..len].copy_from_slice(&bytes[..len]);
    dst[len] = 0;
}

pub fn register(
    category: DeviceCategory,
    name: &str,
    vendor: &str,
    model: &str,
    bus: &str,
    address: u64,
    irq: u8,
    state: DeviceState,
) -> Option<u32> {
    let mut reg = REGISTRY.lock();
    if reg.count >= MAX_DEVICES {
        return None;
    }

    let id = reg.next_id;
    reg.next_id += 1;

    let idx = reg.count;
    let mut dev = PurpleDevice::empty();
    dev.id = id;
    dev.category = category;
    dev.state = state;
    dev.address = address;
    dev.irq = irq;

    copy_slice(&mut dev.name, name);
    copy_slice(&mut dev.vendor, vendor);
    copy_slice(&mut dev.model, model);
    copy_slice(&mut dev.bus, bus);

    reg.devices[idx] = dev;
    reg.count += 1;
    Some(id)
}

pub fn init() {
    serial::println("PurpleDetect: Peripheral Discovery and Hardware Inventory Daemon online");
}

pub fn scan_all() {
    #[cfg(target_arch = "x86_64")]
    scan_all_x86();
    #[cfg(target_arch = "aarch64")]
    scan_all_arm64();
}

/// ARM64 platform discovery: devices come from the device tree.
#[cfg(target_arch = "aarch64")]
fn scan_all_arm64() {
    use crate::arch::aarch64::dtb;
    if let Some(base) = dtb::uart_base() {
        register(DeviceCategory::Serial, "PL011", "ARM", "PrimeCell UART",
                 "MMIO", base as u64, 0x21, DeviceState::Active);
    }
    if let Some(base) = dtb::gic_base() {
        register(DeviceCategory::Interrupt, "GICV2", "ARM", "Generic Interrupt Controller v2",
                 "MMIO", base as u64, 0, DeviceState::Active);
    }
    register(DeviceCategory::Timer, "GENTIMER", "ARM", "ARM Generic Timer",
             "MMIO", 0, 0x1E, DeviceState::Active);
    for index in 0..dtb::cpu_count() {
        if let Some(mpidr) = dtb::cpu_mpidr(index) {
            register(DeviceCategory::Bus, "CPU", "ARM", "ARM64 CPU core",
                     "MPIDR", mpidr as u64, 0, DeviceState::Active);
        }
    }
    let reg = REGISTRY.lock();
    serial::print("PurpleDetect: Hardware inventory completed: ");
    serial::print_u64(reg.count as u64);
    serial::println(" discovered peripherals registered.");
}

#[cfg(target_arch = "x86_64")]
fn scan_all_x86() {
    // 1. Builtin ISA System Peripherals
    register(
        DeviceCategory::Serial,
        "COM1",
        "National Semi",
        "16550A UART Serial",
        "ISA",
        0x3F8,
        4,
        DeviceState::Active,
    );
    register(
        DeviceCategory::Timer,
        "PIT",
        "Intel",
        "8254 Programmable Timer",
        "ISA",
        0x40,
        0,
        DeviceState::Active,
    );
    register(
        DeviceCategory::Input,
        "PS2KBD",
        "IBM/Standard",
        "PS/2 Keyboard Controller",
        "ISA",
        0x60,
        1,
        DeviceState::Active,
    );
    register(
        DeviceCategory::Input,
        "PS2MOU",
        "Synaptics",
        "PS/2 Auxiliary Mouse",
        "ISA",
        0x60,
        12,
        DeviceState::Active,
    );
    register(
        DeviceCategory::Interrupt,
        "LAPIC",
        "Intel/AMD",
        "Local APIC Controller",
        "MMIO",
        0xFEE00000,
        0,
        DeviceState::Active,
    );
    register(
        DeviceCategory::Storage,
        "ATA_PRI",
        "Standard",
        "IDE Primary Controller",
        "ISA",
        0x1F0,
        14,
        DeviceState::Active,
    );
    register(
        DeviceCategory::Storage,
        "ATA_SEC",
        "Standard",
        "IDE Secondary Controller",
        "ISA",
        0x170,
        15,
        DeviceState::Active,
    );

    // 2. Discover and Register PCI Devices
    crate::drivers::pci::for_each_device(|pdev| {
        let cat = match pdev.class_id {
            0x01 => DeviceCategory::Storage,
            0x02 => DeviceCategory::Network,
            0x03 => DeviceCategory::Display,
            0x04 => DeviceCategory::Audio,
            0x06 => DeviceCategory::Bridge,
            0x0C => DeviceCategory::Bus,
            _ => DeviceCategory::Unknown,
        };

        let bdf_addr =
            ((pdev.bus as u64) << 16) | ((pdev.slot as u64) << 11) | ((pdev.func as u64) << 8);
        register(
            cat,
            "PCI_DEV",
            pdev.vendor_name(),
            pdev.model_name(),
            "PCI",
            bdf_addr,
            pdev.irq_line,
            DeviceState::Active,
        );
    });

    // 3. Discover and Register Filesystem Drivers and VFS Engines
    crate::fs::fs_registry::register_with_purple_detect();

    let reg = REGISTRY.lock();
    serial::print("PurpleDetect: Hardware inventory completed: ");
    serial::print_u64(reg.count as u64);
    serial::println(" discovered peripherals registered.");
}

pub fn print_table() {
    let reg = REGISTRY.lock();
    let header =
        "\n=== PurpleDetect Hardware & Removable Device Registry ===\n  Discovered Devices: ";
    serial::print(header);
    serial::print_u64(reg.count as u64);
    serial::println(
        "\n\n  ID   NAME          CATEGORY    STATE       BUS    ADDRESS     IRQ  VENDOR / MODEL",
    );
    serial::println(
        "  --------------------------------------------------------------------------------",
    );

    #[cfg(target_arch = "x86_64")]
    if video::is_available() && !crate::compositor::is_running() {
        video::puts(header);
    }

    for i in 0..reg.count {
        let d = &reg.devices[i];
        serial::print("  #");
        serial::print_u64(d.id as u64);
        if d.id < 10 {
            serial::print("   ");
        } else {
            serial::print("  ");
        }
        let name_str = core::str::from_utf8(&d.name)
            .unwrap_or("")
            .trim_matches(char::from(0));
        serial::print(name_str);
        let pad = if name_str.len() < 14 {
            14 - name_str.len()
        } else {
            2
        };
        for _ in 0..pad {
            serial::print(" ");
        }
        let cat_str = d.category.as_str();
        serial::print(cat_str);
        for _ in cat_str.len()..12 {
            serial::print(" ");
        }
        let st_str = d.state.as_str();
        serial::print(st_str);
        for _ in st_str.len()..12 {
            serial::print(" ");
        }
        let bus_str = core::str::from_utf8(&d.bus)
            .unwrap_or("")
            .trim_matches(char::from(0));
        serial::print(bus_str);
        for _ in bus_str.len()..7 {
            serial::print(" ");
        }
        serial::print("0x");
        serial::print_hex(d.address);
        serial::print("  ");
        serial::print_u64(d.irq as u64);
        serial::print("  ");
        let ven_str = core::str::from_utf8(&d.vendor)
            .unwrap_or("")
            .trim_matches(char::from(0));
        let mod_str = core::str::from_utf8(&d.model)
            .unwrap_or("")
            .trim_matches(char::from(0));
        serial::print(ven_str);
        serial::print(" - ");
        serial::println(mod_str);
    }
    serial::println(
        "  --------------------------------------------------------------------------------\n",
    );
}

pub fn get_device_count() -> usize {
    REGISTRY.lock().count
}

pub fn get_device(index: usize) -> Option<PurpleDevice> {
    let reg = REGISTRY.lock();
    if index < reg.count {
        Some(reg.devices[index])
    } else {
        None
    }
}

/// Check if any registered device belongs to the specified DeviceCategory
pub fn has_category(cat: DeviceCategory) -> bool {
    let reg = REGISTRY.lock();
    for i in 0..reg.count {
        if reg.devices[i].category == cat {
            return true;
        }
    }
    false
}

/// Check if any discovered PCI device matches the given vendor and device ID
#[cfg(target_arch = "x86_64")]
pub fn has_pci_device(vendor_id: u16, device_id: u16) -> bool {
    let mut found = false;
    crate::drivers::pci::for_each_device(|pdev| {
        if pdev.vendor_id == vendor_id && (device_id == 0xFFFF || pdev.device_id == device_id) {
            found = true;
        }
    });
    found
}

/// Check if any discovered PCI device matches a given class code
#[cfg(target_arch = "x86_64")]
pub fn has_pci_class(class_id: u8) -> bool {
    let mut found = false;
    crate::drivers::pci::for_each_device(|pdev| {
        if pdev.class_id == class_id {
            found = true;
        }
    });
    found
}

/// Orchestrate dynamic loading of matching drivers from the APDRV bundle
pub fn load_matching_drivers() -> (usize, usize) {
    #[cfg(target_arch = "x86_64")]
    {
        crate::kernel::apdrv::load_matching_drivers()
    }
    #[cfg(target_arch = "aarch64")]
    {
        (0, 0)
    }
}
