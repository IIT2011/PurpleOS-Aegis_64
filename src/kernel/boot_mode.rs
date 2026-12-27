//! Kernel Boot Mode & Hardware Environment Detection (`boot_mode.rs`)
//!
//! Determines at boot whether Purple OS is running as:
//!   1. **BootMode**: `LiveUsb` (UEFI ramdisk or USB-backed root volume) vs
//!      `InstalledSystem` (persistent internal NVMe/SATA/SSD/HDD disk).
//!   2. **HardwareEnv**: `RealHardware` (bare-metal laptop/desktop) vs
//!      `VMware` (VMware Workstation / Player / Fusion / ESXi) vs
//!      `Qemu` (QEMU TCG, QEMU/KVM, or QEMU PCI devices `1234:1111`/`1b36:*`) vs
//!      `VirtualMachine` (VirtualBox, Hyper-V, Xen, other hypervisors).
//!
//! Broadcasts the result to the serial boot log, desktop notification toast
//! service (`desktop_services::notify`), and AegisShell (`bootmode` query) so
//! Ring-3 system apps (Settings, System Monitor, Terminal) can adapt cleanly.

use crate::arch::x86_64::boot::AEGIS_UEFI_RAMDISK;
use crate::drivers::block_dev::StorageCategory;
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, Ordering};

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum BootMode {
    InstalledSystem,
    LiveUsb,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum HardwareEnv {
    RealHardware,
    VMware,
    Qemu,
    VirtualMachine,
}

#[derive(Copy, Clone)]
pub struct BootModeState {
    pub initialized: bool,
    pub mode: BootMode,
    pub hw_env: HardwareEnv,
    pub ramdisk_backed: bool,
    pub root_category: StorageCategory,
    pub hv_vendor: [u8; 12],
    pub hv_vendor_len: usize,
}

impl BootModeState {
    const fn empty() -> Self {
        Self {
            initialized: false,
            mode: BootMode::InstalledSystem,
            hw_env: HardwareEnv::RealHardware,
            ramdisk_backed: false,
            root_category: StorageCategory::Ssd,
            hv_vendor: [0; 12],
            hv_vendor_len: 0,
        }
    }

    pub fn hv_vendor_str(&self) -> &str {
        core::str::from_utf8(&self.hv_vendor[..self.hv_vendor_len]).unwrap_or("Unknown")
    }
}

static STATE: Spinlock<BootModeState> = Spinlock::new(BootModeState::empty());
static IS_LIVE: AtomicBool = AtomicBool::new(false);
static IS_REAL_HW: AtomicBool = AtomicBool::new(true);
static IS_QEMU: AtomicBool = AtomicBool::new(false);
static IS_VMWARE: AtomicBool = AtomicBool::new(false);

fn has_qemu_pci_device() -> bool {
    let mut found = false;
    crate::drivers::pci::for_each_device(|dev| {
        if dev.vendor_id == 0x1B36
            || (dev.vendor_id == 0x1234 && dev.device_id == 0x1111)
            || dev.vendor_id == 0x1AF4
        {
            found = true;
        }
    });
    found
}

pub fn has_vmware_pci_device() -> bool {
    let mut found = false;
    crate::drivers::pci::for_each_device(|dev| {
        if dev.vendor_id == 0x15AD {
            found = true;
        }
    });
    found
}

#[cfg(target_arch = "x86_64")]
fn detect_hardware_env() -> (HardwareEnv, [u8; 12], usize) {
    let ecx: u32;
    unsafe {
        core::arch::asm!(
            "push rbx",
            "mov eax, 1",
            "cpuid",
            "pop rbx",
            out("ecx") ecx,
            out("eax") _,
            out("edx") _,
        );
    }

    let qemu_pci = has_qemu_pci_device();
    let vmware_pci = has_vmware_pci_device();

    // CPUID.1:ECX[31] == 0: no hypervisor bit, still check PCI signatures
    if (ecx & (1 << 31)) == 0 {
        if vmware_pci && !qemu_pci {
            let mut v = [0u8; 12];
            v[..10].copy_from_slice(b"VMware-PCI");
            return (HardwareEnv::VMware, v, 10);
        }
        if qemu_pci {
            let mut v = [0u8; 12];
            v[..8].copy_from_slice(b"QEMU-PCI");
            return (HardwareEnv::Qemu, v, 8);
        }
        return (HardwareEnv::RealHardware, [0; 12], 0);
    }

    let ebx: u32;
    let ecx_hv: u32;
    let edx_hv: u32;
    unsafe {
        core::arch::asm!(
            "push rbx",
            "mov eax, 0x40000000",
            "cpuid",
            "mov {0:e}, ebx",
            "pop rbx",
            out(reg) ebx,
            out("ecx") ecx_hv,
            out("edx") edx_hv,
            out("eax") _,
        );
    }
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&ecx_hv.to_le_bytes());
    vendor[8..12].copy_from_slice(&edx_hv.to_le_bytes());

    let mut len = 12usize;
    while len > 0 && (vendor[len - 1] == 0 || vendor[len - 1] == b' ') {
        len -= 1;
    }

    let vstr = core::str::from_utf8(&vendor[..len]).unwrap_or("");
    if vstr == "VMwareVMware" {
        return (HardwareEnv::VMware, vendor, len);
    }
    if vstr == "TCGTCGTCGTCG" || (vstr.starts_with("KVMKVMKVM") && qemu_pci) || qemu_pci {
        return (HardwareEnv::Qemu, vendor, len);
    }
    if vmware_pci {
        return (HardwareEnv::VMware, vendor, len);
    }

    (HardwareEnv::VirtualMachine, vendor, len)
}

#[cfg(not(target_arch = "x86_64"))]
fn detect_hardware_env() -> (HardwareEnv, [u8; 12], usize) {
    (HardwareEnv::RealHardware, [0; 12], 0)
}

/// Detect boot mode and hardware environment after `storage::init()`, store
/// globally, log to serial, and queue a desktop notification for the system.
pub fn detect_and_announce(boot_flags: u32) {
    let ramdisk_backed = (boot_flags & AEGIS_UEFI_RAMDISK) != 0;

    let root_dev_idx = {
        let st = crate::kernel::storage::STORAGE.lock();
        if st.fs_mounted { Some(st.dev_index) } else { None }
    };
    let root_category = root_dev_idx
        .and_then(|idx| crate::drivers::block_dev::with_dev(idx, |d| d.category()))
        .unwrap_or(if ramdisk_backed {
            StorageCategory::Usb
        } else {
            StorageCategory::Ssd
        });

    let mode = if ramdisk_backed
        || matches!(
            root_category,
            StorageCategory::Usb | StorageCategory::Sdxc | StorageCategory::Sdhc
        )
    {
        BootMode::LiveUsb
    } else {
        BootMode::InstalledSystem
    };

    let (hw_env, hv_vendor, hv_vendor_len) = detect_hardware_env();

    IS_LIVE.store(mode == BootMode::LiveUsb, Ordering::Release);
    IS_REAL_HW.store(hw_env == HardwareEnv::RealHardware, Ordering::Release);
    IS_QEMU.store(hw_env == HardwareEnv::Qemu, Ordering::Release);
    IS_VMWARE.store(hw_env == HardwareEnv::VMware, Ordering::Release);

    {
        let mut st = STATE.lock();
        st.initialized = true;
        st.mode = mode;
        st.hw_env = hw_env;
        st.ramdisk_backed = ramdisk_backed;
        st.root_category = root_category;
        st.hv_vendor = hv_vendor;
        st.hv_vendor_len = hv_vendor_len;
    }

    let vstr = core::str::from_utf8(&hv_vendor[..hv_vendor_len]).unwrap_or("");
    let qemu_accel = if vstr == "TCGTCGTCGTCG" {
        "TCG"
    } else if vstr.starts_with("KVMKVMKVM") {
        "KVM"
    } else {
        "PCI"
    };

    // 1. Announce on kernel serial / boot log
    crate::drivers::serial::print("BootMode: ");
    match mode {
        BootMode::LiveUsb => {
            if ramdisk_backed {
                crate::drivers::serial::print("LIVE USB SESSION (RAM-backed AegisFS v4)");
            } else {
                crate::drivers::serial::print("LIVE USB SESSION (USB-backed AegisFS v4)");
            }
        }
        BootMode::InstalledSystem => {
            crate::drivers::serial::print("INSTALLED SYSTEM (Persistent Internal Disk)");
        }
    }
    crate::drivers::serial::print(" | Hardware: ");
    match hw_env {
        HardwareEnv::RealHardware => crate::drivers::serial::println("REAL HARDWARE (Bare-Metal)"),
        HardwareEnv::VMware => crate::drivers::serial::println("VMWARE (Workstation/ESXi)"),
        HardwareEnv::Qemu => {
            crate::drivers::serial::print("QEMU (");
            crate::drivers::serial::print(qemu_accel);
            crate::drivers::serial::println(")");
        }
        HardwareEnv::VirtualMachine => {
            crate::drivers::serial::print("VIRTUAL MACHINE (");
            crate::drivers::serial::print(if vstr.is_empty() { "Hypervisor" } else { vstr });
            crate::drivers::serial::println(")");
        }
    }

    // 2. Pass the message on to the desktop notification service
    use crate::kernel::desktop_services::{notify, NotificationLevel};
    match (mode, hw_env) {
        (BootMode::LiveUsb, HardwareEnv::RealHardware) => {
            let _ = notify(
                "Live USB Mode (Bare-Metal)",
                "Running Purple OS from RAM-backed AegisFS v4. Changes stay in memory until installed.",
                NotificationLevel::Info,
            );
        }
        (BootMode::LiveUsb, HardwareEnv::VMware) => {
            let _ = notify(
                "Live USB Mode (VMware)",
                "Running Purple OS live session inside VMware with native Guest Tools.",
                NotificationLevel::Info,
            );
        }
        (BootMode::LiveUsb, HardwareEnv::Qemu) => {
            let _ = notify(
                "Live USB Mode (QEMU)",
                "Running Purple OS live USB session inside QEMU (RAM-backed AegisFS v4).",
                NotificationLevel::Info,
            );
        }
        (BootMode::LiveUsb, HardwareEnv::VirtualMachine) => {
            let _ = notify(
                "Live USB Mode (VM)",
                "Running Purple OS live USB session from RAM-backed AegisFS v4.",
                NotificationLevel::Info,
            );
        }
        (BootMode::InstalledSystem, HardwareEnv::RealHardware) => {
            let _ = notify(
                "Purple OS System Ready",
                "Booted from persistent internal AegisFS v4 storage on bare-metal hardware.",
                NotificationLevel::Success,
            );
        }
        (BootMode::InstalledSystem, HardwareEnv::VMware) => {
            let _ = notify(
                "Purple OS System Ready (VMware)",
                "Booted from persistent AegisFS v4 virtual disk inside VMware.",
                NotificationLevel::Success,
            );
        }
        (BootMode::InstalledSystem, HardwareEnv::Qemu) => {
            let _ = notify(
                "Purple OS System Ready (QEMU)",
                "Booted from persistent AegisFS v4 disk image inside QEMU.",
                NotificationLevel::Info,
            );
        }
        (BootMode::InstalledSystem, HardwareEnv::VirtualMachine) => {
            let _ = notify(
                "Purple OS System Ready (VM)",
                "Booted from persistent AegisFS v4 virtual disk.",
                NotificationLevel::Info,
            );
        }
    }
}

pub fn is_live_boot() -> bool {
    IS_LIVE.load(Ordering::Acquire)
}

pub fn is_real_hardware() -> bool {
    IS_REAL_HW.load(Ordering::Acquire)
}

pub fn is_qemu() -> bool {
    IS_QEMU.load(Ordering::Acquire)
}

pub fn is_vmware() -> bool {
    IS_VMWARE.load(Ordering::Acquire)
}

pub fn snapshot() -> BootModeState {
    *STATE.lock()
}

/// Human-readable status string for AegisShell (`bootmode`) and Ring-3 apps.
pub fn format_status(buf: &mut [u8]) -> usize {
    let st = snapshot();
    let mode_s = match st.mode {
        BootMode::LiveUsb => "live-usb",
        BootMode::InstalledSystem => "installed",
    };
    let backing_s = if st.ramdisk_backed { "ramdisk" } else { "disk" };
    let hw_s = match st.hw_env {
        HardwareEnv::RealHardware => "real-hardware",
        HardwareEnv::VMware => "vmware",
        HardwareEnv::Qemu => "qemu",
        HardwareEnv::VirtualMachine => "virtual-machine",
    };

    let mut pos = 0usize;
    let parts: [&str; 7] = [
        "boot_mode=",
        mode_s,
        " backing=",
        backing_s,
        " hardware=",
        hw_s,
        "\n",
    ];
    for p in parts {
        let bytes = p.as_bytes();
        let avail = buf.len().saturating_sub(pos);
        let n = bytes.len().min(avail);
        buf[pos..pos + n].copy_from_slice(&bytes[..n]);
        pos += n;
    }
    pos
}
