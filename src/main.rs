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

#[cfg(target_arch = "x86_64")]
pub const KERNEL_NAME: &str = "Aegisx64";
#[cfg(target_arch = "aarch64")]
pub const KERNEL_NAME: &str = "AegisARM64";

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
    #[cfg(target_arch = "x86_64")]
    loop {
        arch::x86_64::cpu::cli();
        arch::x86_64::cpu::hlt();
    }
    #[cfg(target_arch = "aarch64")]
    loop {
        arch::aarch64::halt_wait();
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
    if magic != AEGIS_UEFI_BOOT_MAGIC || mbi_addr == 0 {
        security::aegis_detect::halt_boot("kernel requires the native UEFI disk loader");
    }
    let boot_info = unsafe { &*(mbi_addr as *const MultibootInfo) };
    if boot_info.flags & AEGIS_UEFI_DISK_KERNEL == 0 {
        security::aegis_detect::halt_boot("kernel must be loaded from /System/Kernel");
    }
    drivers::serial::println("AegisX64 native UEFI disk loader detected");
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

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".global _start",
    ".section .text._start",
    "_start:",
    // Mask every interrupt before touching any state: VBAR_EL1 is not ours
    // yet, so a pending IRQ would vector through firmware's table.
    "msr daifset, #0xf",
    // EL1 runs on SP_EL1.  If the core entered with SPSel=0, setting up SP
    // would silently write SP_EL0 and every EL1 exception would use an
    // uninitialised SP_EL1.
    "msr spsel, #1",
    // Privilege-level contract: run at EL1, dropping from EL2 when firmware
    // entered there.  Entering at EL3/EL0 is refused with a diagnostic
    // instead of trapping on cpacr_el1/sctlr_el1 accesses.
    "mrs x3, currentel",
    "and x3, x3, #0xc",
    "cmp x3, #0x4",
    "b.eq aarch64_el1_entry",
    "cmp x3, #0x8",
    "b.eq aarch64_el2_drop",
    "b aarch64_unsupported_el",
    "aarch64_el2_drop:",
    // EL2 -> EL1: EL1 is AArch64 (HCR_EL2.RW=1), FP/SIMD and the EL1
    // physical timer are untrapped, and eret returns to EL1h with DAIF
    // masked.
    "mov x4, #0x80000000",
    "msr hcr_el2, x4",
    "mov x4, #0x300000",
    "msr cptr_el2, x4",
    "mrs x4, cnthctl_el2",
    "orr x4, x4, #0x3",
    "msr cnthctl_el2, x4",
    "adrp x4, aarch64_el1_entry",
    "add x4, x4, :lo12:aarch64_el1_entry",
    "msr elr_el2, x4",
    "mov x4, #0x3c5",
    "msr spsr_el2, x4",
    "eret",
    "aarch64_el1_entry:",
    // Boot stack from the linker script (inside .bss, guard page below),
    // 16-byte aligned for AAPCS and SCTLR_EL1.SA.
    "adrp x1, __boot_stack_top",
    "add x1, x1, :lo12:__boot_stack_top",
    "bic x1, x1, #0xf",
    "mov sp, x1",
    // EL1 must not trap FP/SIMD: the compiler emits NEON for bulk zeroing.
    "mrs x2, cpacr_el1",
    "orr x2, x2, #(0x3 << 20)",
    "msr cpacr_el1, x2",
    "isb",
    "bl aarch64_main",
    "1:",
    "wfi",
    "b 1b",
    "aarch64_unsupported_el:",
    // Park with an explicit message over the QEMU PL011.  x3 = CurrentEL.
    "mov x0, #0x09000000",
    "adrp x1, 9f",
    "add x1, x1, :lo12:9f",
    "2:",
    "ldrb w2, [x1], #1",
    "cbz w2, 3f",
    "str w2, [x0]",
    "b 2b",
    "3:",
    "wfi",
    "b 3b",
    "9:",
    ".asciz \"AegisARM64: FATAL: unsupported exception level (need EL1 or EL2)\\n\"",
);

#[cfg(target_arch = "aarch64")]
#[unsafe(no_mangle)]
pub extern "C" fn aarch64_main(dtb: *const u8) -> ! {
    // QEMU/Firmware passes the flattened device tree in x0.
    drivers::serial::init();
    // x0 is the firmware/bootloader contract (DTB pointer). A fixed QEMU
    // loader address is used only when firmware passes null; real firmware
    // must provide x0. The address is a dev-boot convention, not a hardware MMIO map.
    const QEMU_VIRT_DTB_FALLBACK: usize = 0x4400_0000;
    let dtb_address = if (dtb as usize) != 0 {
        dtb as usize
    } else {
        crate::kprintln!("DTB: firmware x0 was null; using QEMU dev fallback 0x{:x}", QEMU_VIRT_DTB_FALLBACK);
        QEMU_VIRT_DTB_FALLBACK
    };
    crate::kprintln!("DTB: x0=0x{:x} using=0x{:x}", dtb as usize, dtb_address);
    let discovered = arch::aarch64::dtb::init(dtb_address);
    crate::kprintln!("{}: PL011 console online", KERNEL_NAME);
    if !discovered {
        // Fail closed: without the DTB there is no RAM window, no GIC and no
        // PSCI conduit; continuing would run half-initialized.
        arch::aarch64::halt_forever("no usable device tree");
    }
    if let Some((base, size)) = arch::aarch64::dtb::memory() {
        crate::kprintln!("DTB: memory 0x{:x} ({} MiB)", base, size / (1024 * 1024));
    }
    if let Some(base) = arch::aarch64::dtb::uart_base() {
        crate::kprintln!("DTB: PL011 uart 0x{:x}", base);
    }
    crate::kprintln!("DTB: parsed {} device tree", "aarch64");
    arch::aarch64::vectors::init();
    arch::aarch64::memory::init(dtb_address, 1024 * 1024);
    if !arch::aarch64::memory::is_ready() {
        arch::aarch64::halt_forever("physical memory manager failed to initialise");
    }
    arch::aarch64::vmm::init();
    crate::mm::heap::init();
    let probe = alloc::vec![1u32, 2, 3];
    crate::kprintln!(
        "AegisARM64 memory: heap probe ok ({} items, {} KiB free)",
        probe.len(),
        arch::aarch64::memory::free_bytes() / 1024
    );
    drop(probe);
    if !mm::vmm::run_vmm_ownership_tests() {
        crate::kprintln!("AegisARM64 MMU: page-table self-test failed");
    }
    let Some(gic) = arch::aarch64::dtb::gic_base() else {
        arch::aarch64::halt_forever("no GICv2 found");
    };
    crate::kprintln!("aarch64: GICv2 at 0x{:x}, starting 100 Hz timer", gic);
    arch::aarch64::gic::init(gic);
    arch::aarch64::timer::init(100);
    crate::drivers::pit::init(100);
    unsafe { core::arch::asm!("msr daifclr, #2", options(nostack)) };
    drivers::purple_detect::init();
    drivers::purple_detect::scan_all();
    // PSCI conduit validation: HVC needs EL2 (from EL1), SMC needs EL3.  An
    // unvalidated conduit would execute an undefined instruction instead of
    // the PSCI call, so refuse it and stay uniprocessor instead.
    match arch::aarch64::validate_psci_conduit(arch::aarch64::dtb::psci_method()) {
        Ok(()) => kernel::smp::init(),
        Err(reason) => {
            crate::kprintln!("AegisARM64 SMP: PSCI conduit refused: {}", reason);
        }
    }

    // Storage bring-up: virtio-mmio disks on the QEMU virt aperture, then
    // the AegisFS mount that the trust chain reads from.
    drivers::storage::virtio_mmio::init();
    kernel::driver_model::init();
    kernel::storage::init();
    fs::fs_registry::init();
    if kernel::storage::is_mounted() {
        kernel::health::mark_boot_phase(kernel::health::BootPhase::StorageMount);
        drivers::serial::println("Boot milestone: system filesystem mounted");
    }

    // AegisDetect: manifest, command database and path database verification.
    security::aegis_detect::init();
    security::aegis_detect::enforce_boot_policy();
    drivers::serial::println("Boot milestone: AegisDetect trust checks complete");

    // Native module loading. APDRV modules in /System/Drivers are x86-64
    // native code; the ARM64 loader refuses them rather than executing a
    // foreign instruction set.
    kernel::ksym::init();
    kernel::apdrv::init();
    kernel::apexec::init();

    crate::kprintln!("{}: {} online", KERNEL_NAME, arch::aarch64::sched::SCHEDULER_NAME);
    arch::aarch64::sched::init();

    // ARM64 bring-up shell: real VFS/cmddb-backed serial REPL.
    // Full x86 desktop/compositor shell is not ported yet.
    drivers::serial::println("Boot milestone: ARM64 serial shell ready (desktop/compositor not yet ported)");
    arch::aarch64::serial_shell::run();
}

#[cfg(target_arch = "aarch64")]
extern "C" fn arm_task_a() -> ! {
    loop {
        crate::kprintln!("AegisSchedARM64: task A");
        for _ in 0..200_000u64 {
            core::hint::spin_loop();
        }
    }
}

#[cfg(target_arch = "aarch64")]
extern "C" fn arm_task_b() -> ! {
    loop {
        crate::kprintln!("AegisSchedARM64: task B");
        for _ in 0..200_000u64 {
            core::hint::spin_loop();
        }
    }
}
