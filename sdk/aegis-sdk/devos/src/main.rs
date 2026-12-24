#![no_std]
#![no_main]

extern crate alloc;

#[cfg(target_arch = "x86_64")]
use core::arch::global_asm;
use core::panic::PanicInfo;

// Link early boot & low-level assembly stubs directly into the binary
#[cfg(target_arch = "x86_64")]
global_asm!(include_str!("boot.s"), options(att_syntax));
#[cfg(target_arch = "x86_64")]
global_asm!(
    include_str!("arch/x86_64/interrupts.s"),
    options(att_syntax)
);
#[cfg(target_arch = "x86_64")]
global_asm!(include_str!("kernel/switch.s"), options(att_syntax));
#[cfg(target_arch = "x86_64")]
global_asm!(include_str!("kernel/syscall_entry.s"), options(att_syntax));
#[cfg(target_arch = "x86_64")]
global_asm!(include_str!("kernel/smp_trampoline.s"), options(att_syntax));
pub mod arch;
#[cfg(target_arch = "x86_64")]
pub mod compositor;
pub mod crypto;
pub mod drivers;
pub mod fs;
#[cfg(target_arch = "x86_64")]
pub mod glassy;
pub mod kernel;
pub mod mm;
#[cfg(target_arch = "x86_64")]
pub mod net;
pub mod security;
pub mod sync;
#[cfg(target_arch = "x86_64")]
pub mod ui;
#[cfg(target_arch = "x86_64")]
pub mod zyrix;

pub const KERNEL_NAME: &str = "Aegisx64";

extern "C" {
    static _kernel_start: u8;
    static _kernel_end: u8;
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    drivers::serial::println("=================================================");
    drivers::serial::println("!!! KERNEL PANIC (Pure Rust Bare-Metal Crash) !!!");
    drivers::serial::println("=================================================");
    if let Some(loc) = info.location() {
        drivers::serial::print("Location: ");
        drivers::serial::print(loc.file());
        drivers::serial::print(":");
        drivers::serial::print_u64(loc.line() as u64);
        drivers::serial::println("");
    }
    kprintln!("Message: {}", info.message());
    loop {
        arch::x86_64::cpu::cli();
        arch::x86_64::cpu::hlt();
    }
}

// DEV-OS ONLY (SDK copy): synthesized MultibootInfo for direct QEMU
// `-kernel` booting when no UEFI loader handoff is present. Memory map:
// conventional low region + 254 MiB main region (entered as available).
#[cfg(feature = "dev-os")]
mod dev_boot {
    use crate::arch::x86_64::boot::MultibootInfo;
    static mut MMAP: [u8; 48] = [
        20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 252, 9, 0, 0, 0, 0, 0, 1, 0, 0, 0, 20, 0, 0, 0, 0,
        0, 16, 0, 0, 0, 0, 0, 0, 0, 240, 15, 0, 0, 0, 0, 1, 0, 0, 0,
    ];
    static mut INFO: MultibootInfo = MultibootInfo {
        flags: 0x41, // MEM_VALID | MEM_MAP
        mem_lower: 639,
        mem_upper: 260096,
        boot_device: 0,
        cmdline: 0,
        mods_count: 0,
        mods_addr: 0,
        syms: [0; 4],
        mmap_length: 48,
        mmap_addr: 0, // patched in info()
        drives_length: 0,
        drives_addr: 0,
        config_table: 0,
        boot_loader_name: 0,
        apm_table: 0,
        vbe_control_info: 0,
        vbe_mode_info: 0,
        vbe_mode: 0,
        vbe_interface_seg: 0,
        vbe_interface_off: 0,
        vbe_interface_len: 0,
        framebuffer_addr: 0,
        framebuffer_pitch: 0,
        framebuffer_width: 0,
        framebuffer_height: 0,
        framebuffer_bpp: 0,
        framebuffer_type: 0,
        color_info: [0; 6],
    };
    pub fn info() -> &'static MultibootInfo {
        unsafe {
            INFO.mmap_addr = &raw const MMAP as u32;
            &INFO
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[unsafe(no_mangle)]
pub extern "C" fn _start_rust(mbi_addr: u32, magic: u32) -> ! {
    // 1. Initialize COM1 UART serial logging
    drivers::serial::init();
    security::aegis_detect::init();

    drivers::serial::println("=================================================");
    crate::kprintln!("{} Kernel (Purple OS) Initializing (Pure Rust Edition)", KERNEL_NAME);
    drivers::serial::println("=================================================");

    let kstart = &raw const _kernel_start as usize;
    let kend = &raw const _kernel_end as usize;
    drivers::serial::print("Kernel binary loaded: 0x");
    drivers::serial::print_hex(kstart as u64);
    drivers::serial::print(" to 0x");
    drivers::serial::print_hex(kend as u64);
    drivers::serial::println("");

    use arch::x86_64::boot::{AEGIS_UEFI_BOOT_MAGIC, AEGIS_UEFI_DISK_KERNEL, MultibootInfo};
    #[cfg(feature = "dev-os")]
    {
        drivers::serial::println("=================================================");
        drivers::serial::println("DEV-OS BUILD — FOR DEVELOPMENT ONLY");
        drivers::serial::println("Not for daily use. User installs and online repos are disabled.");
        drivers::serial::println("=================================================");
    }
    #[cfg(feature = "dev-os")]
    let dev_direct_boot = magic != AEGIS_UEFI_BOOT_MAGIC || mbi_addr == 0;
    let boot_info: &MultibootInfo = 'boot: {
        // DEV-OS ONLY (SDK copy): relaxed direct boot for QEMU `-kernel`.
        // Production kernels halt here and require the UEFI disk loader.
        #[cfg(feature = "dev-os")]
        if dev_direct_boot {
            break 'boot dev_boot::info();
        }
        if magic != AEGIS_UEFI_BOOT_MAGIC || mbi_addr == 0 {
            security::aegis_detect::halt_boot("kernel requires the native UEFI disk loader");
        }
        let info = unsafe { &*(mbi_addr as *const MultibootInfo) };
        if info.flags & AEGIS_UEFI_DISK_KERNEL == 0 {
            security::aegis_detect::halt_boot("kernel must be loaded from /System/Kernel");
        }
        drivers::serial::println("AegisX64 native UEFI disk loader detected");
        info
    };
    let mbi = Some(boot_info);

    #[cfg(feature = "signed-components")]
    if boot_info.flags & arch::x86_64::boot::AEGIS_UEFI_SECURE_BOOT == 0
    {
        security::aegis_detect::halt_boot("protected kernel requires a Secure Boot UEFI handoff");
    }

    // 2. Discover CPU features via CPUID
    arch::x86_64::cpu::init_bsp();

    // 3. Physical Memory Manager (PMM)
    if let Err(reason) = mm::pmm::init(boot_info, kstart, kend) {
        security::aegis_detect::halt_boot(reason);
    }

    // 4. Virtual Memory Manager (VMM) & CR0.WP
    mm::vmm::init();

    // 4b. Dynamic Kernel Heap Allocator (GlobalAlloc)
    mm::heap::init();
    drivers::serial::println("Boot milestone: memory ready");

    // 5. GDT, TSS and IDT
    arch::x86_64::gdt::init();
    arch::x86_64::idt::init();

    // 6. Fast Hardware Syscall ABI (MSRs)
    kernel::syscall::init();

    // 7. Core Hardware Timers & Controllers
    arch::x86_64::pic::init();
    drivers::pit::init(100); // 100 Hz = 10 ms ticks
    kernel::health::mark_boot_phase(kernel::health::BootPhase::MemoryInit);
    drivers::keyboard::init();
    drivers::mouse::init();
    drivers::rtc::init();

    // 8. ACPI & Local APIC
    let _ = kernel::acpi::init(mbi);
    let madt = kernel::acpi::get_madt_info();
    let _ = drivers::apic::init(madt.lapic_phys_addr);
    drivers::hpet::init();

    // 9. AegisSched_64 Scheduler
    kernel::task::init();

    // 10. Symmetric Multiprocessing (SMP AP Cores)
    kernel::smp::init();
    kernel::health::mark_boot_phase(kernel::health::BootPhase::CoreInit);
    drivers::serial::println("Boot milestone: core initialization complete");

    // 11. PCI Bus Enumeration
    drivers::pci::init();
    #[cfg(feature = "iommu-enforce")]
    drivers::iommu::enable_identity_translation();
    kernel::driver_model::init();

    // 12. Storage Subsystem & AegisFS Auto-Mount
    kernel::storage::init();
    drivers::storage::virtio_scsi::init();
    drivers::storage::floppy::init();
    drivers::storage::atapi::init();
    drivers::storage::sdhci::init();
    fs::fs_registry::init();
    if kernel::storage::is_mounted() {
        kernel::health::mark_boot_phase(kernel::health::BootPhase::StorageMount);
        drivers::serial::println("Boot milestone: system filesystem mounted");
    }

    // 13. Security & Integrity Subsystems
    security::aegis_detect::enforce_boot_policy();
    if kernel::storage::is_mounted() {
        kernel::storage::set_read_write(true);
    }
    if let Err(reason) = kernel::accounts::init() {
        security::aegis_detect::halt_boot(reason);
    }
    kernel::desktop_lock::init();
    kernel::preferences::init();
    kernel::cpu_power::apply(kernel::preferences::power_profile());
    kernel::app_runtime::init();
    #[cfg(feature = "zyrix-kernel")]
    zyrix::kernel::init();
    drivers::serial::println("Boot milestone: system trust checks complete");

    // 14. Peripheral Discovery Daemon
    drivers::purple_detect::init();
    drivers::purple_detect::scan_all();

    // 15. Dynamic Linker, Symbols & Drivers
    kernel::ksym::init();
    // Voidgate system services load here (after trust policy + ksym,
    // before network use; emergency posture covers frames until READY).
    kernel::sys_services::init();
    drivers::netdev::init();
    net::init();
    kernel::health::mark_boot_phase(kernel::health::BootPhase::NetworkInit);
    drivers::usb::init();
    drivers::usb_uhci::init();
    drivers::usb_ehci::init();
    drivers::usb_hid::init();
    drivers::usb_serial::init();
    drivers::rtl8139::init();
    drivers::e1000e::init();
    drivers::pcnet::init();
    drivers::ne2k::init();
    drivers::virtio_rng::init();
    drivers::virtio_input::init();
    drivers::virtio_serial::init();
    drivers::virtio_9p::init();
    drivers::virtio_balloon::init();
    drivers::virtio_vsock::init();
    drivers::virtio_iommu::init();
    drivers::audio::init();
    drivers::battery::init();
    drivers::smbus::init();
    drivers::tpm::init();
    drivers::ramfb::init();
    if !mbi.is_some_and(drivers::video::has_boot_framebuffer) {
        drivers::gpu::init();
    }
    drivers::gpu_accel::init();
    drivers::gpu3d::init();
    kernel::apdrv::init();
    kernel::apexec::init();
    kernel::health::mark_boot_phase(kernel::health::BootPhase::DriversInit);
    drivers::serial::println("Boot milestone: device initialization pass complete");

    // 16. Linear Framebuffer Driver Initialization
    drivers::font::init_desktop();
    drivers::qxl::init();
    drivers::vmware_svga::init();
    drivers::cirrus::init();
    drivers::video::init(mbi);

    // Leave the firmware logo in the upper framebuffer and show Purple OS below.
    drivers::boot_splash::show();

    // 16b. Direct Boot to Native Compositor (No CUI on display)
    compositor::init();
    compositor::start();
    kernel::health::mark_boot_phase(kernel::health::BootPhase::CompositorInit);

    // 17. Enable Hardware Interrupts
    arch::x86_64::cpu::sti();
    if compositor::is_running() {
        drivers::serial::println("Boot milestone: desktop first frame submitted; input delivery unverified");
    } else {
        drivers::serial::println("Boot milestone: desktop unavailable; serial console selected");
    }
    kernel::health::mark_boot_phase(kernel::health::BootPhase::ShellReady);
    drivers::serial::println("Interrupts enabled, entering AegisShell 2.0 (Rust Edition)...");

    // 18. Launch Interactive Command Shell
    kernel::shell::get_shell().run();
}
