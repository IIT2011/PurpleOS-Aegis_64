//! Real-hardware diagnostics: CPU identity/features, Intel DTS thermal reading,
//! platform timers, ACPI/MADT topology, memory health, and PCI summary.
//!
//! Every field is read directly from live hardware registers/CPUID/kernel state.
//! Unsupported sensors (e.g. Intel DTS on AMD or VMs) honestly report `None`.

#![allow(dead_code)]

use crate::arch::x86_64::cpu;
use crate::drivers::{hpet, pci, serial};
use crate::kernel::acpi;
use crate::mm::{heap, pmm};

const IA32_THERM_STATUS: u32 = 0x19C;
const IA32_TEMPERATURE_TARGET: u32 = 0x1A2;

/// Live CPU identity, ISA/security capabilities, and optional thermal sensor.
#[derive(Clone, Copy, Debug)]
pub struct CpuDiag {
    pub vendor: [u8; 12],
    pub brand: [u8; 48],
    pub sse2: bool,
    pub sse4_2: bool,
    pub avx: bool,
    pub x2apic: bool,
    pub tsc_deadline: bool,
    pub clflush: bool,
    pub rdrand: bool,
    pub hypervisor: bool,
    pub smep: bool,
    pub smap: bool,
    pub umip: bool,
    pub nx: bool,
    pub dts_temp_c: Option<i32>,
}

/// Live platform, timer, ACPI, and memory diagnostics snapshot.
#[derive(Clone, Copy, Debug)]
pub struct PlatformDiag {
    pub com1_present: bool,
    pub hpet_available: bool,
    pub hpet_hz: u64,
    pub hpet_ns: u64,
    pub madt_cpu_count: usize,
    pub lapic_phys_addr: u64,
    pub pmm_free_bytes: u64,
    pub pmm_total_bytes: u64,
    pub heap_allocated: u64,
    pub heap_total: u64,
    pub pci_device_count: usize,
}

/// Combined hardware diagnostic snapshot.
#[derive(Clone, Copy, Debug)]
pub struct HwDiagReport {
    pub cpu: CpuDiag,
    pub platform: PlatformDiag,
}

fn read_msr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags),
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

fn read_cpu_vendor() -> [u8; 12] {
    let leaf0 = cpu::cpuid(0, 0);
    let mut out = [0u8; 12];
    out[0..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
    out[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
    out[8..12].copy_from_slice(&leaf0.ecx.to_le_bytes());
    out
}

fn read_cpu_brand() -> [u8; 48] {
    let mut out = [0u8; 48];
    let max_ext = cpu::cpuid(0x8000_0000, 0).eax;
    if max_ext < 0x8000_0004 {
        return out;
    }
    for (idx, leaf) in (0x8000_0002u32..=0x8000_0004u32).enumerate() {
        let r = cpu::cpuid(leaf, 0);
        let base = idx * 16;
        out[base..base + 4].copy_from_slice(&r.eax.to_le_bytes());
        out[base + 4..base + 8].copy_from_slice(&r.ebx.to_le_bytes());
        out[base + 8..base + 12].copy_from_slice(&r.ecx.to_le_bytes());
        out[base + 12..base + 16].copy_from_slice(&r.edx.to_le_bytes());
    }
    out
}

fn read_intel_dts_temp_c(vendor: &[u8; 12], hypervisor: bool) -> Option<i32> {
    if hypervisor || vendor != b"GenuineIntel" {
        return None;
    }
    let max_leaf = cpu::cpuid(0, 0).eax;
    if max_leaf < 6 {
        return None;
    }
    // CPUID(6).EAX bit 0 = Digital Thermal Sensor (DTS) supported.
    if cpu::cpuid(6, 0).eax & 1 == 0 {
        return None;
    }
    let status = read_msr(IA32_THERM_STATUS);
    // Bit 31 = Reading Valid.
    if status & (1 << 31) == 0 {
        return None;
    }
    let digital_readout = ((status >> 16) & 0x7F) as i32;
    let tj_max = ((read_msr(IA32_TEMPERATURE_TARGET) >> 16) & 0xFF) as i32;
    if tj_max == 0 {
        return None;
    }
    Some(tj_max - digital_readout)
}

fn ascii_trimmed(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("").trim()
}

/// Collect a live hardware diagnostics snapshot from the running machine.
pub fn collect() -> HwDiagReport {
    let max_leaf = cpu::cpuid(0, 0).eax;
    let leaf1 = cpu::cpuid(1, 0);
    let leaf7 = if max_leaf >= 7 {
        cpu::cpuid(7, 0)
    } else {
        cpu::CpuIdResult {
            eax: 0,
            ebx: 0,
            ecx: 0,
            edx: 0,
        }
    };
    let ext_max = cpu::cpuid(0x8000_0000, 0).eax;
    let ext1_edx = if ext_max >= 0x8000_0001 {
        cpu::cpuid(0x8000_0001, 0).edx
    } else {
        0
    };

    let vendor = read_cpu_vendor();
    let hypervisor = leaf1.ecx & (1 << 31) != 0;
    let madt = acpi::get_madt_info();
    let heap_diag = heap::diagnostics();

    HwDiagReport {
        cpu: CpuDiag {
            vendor,
            brand: read_cpu_brand(),
            sse2: leaf1.edx & (1 << 26) != 0,
            sse4_2: leaf1.ecx & (1 << 20) != 0,
            avx: leaf1.ecx & (1 << 28) != 0,
            x2apic: leaf1.ecx & (1 << 21) != 0,
            tsc_deadline: leaf1.ecx & (1 << 24) != 0,
            clflush: leaf1.edx & (1 << 19) != 0,
            rdrand: leaf1.ecx & (1 << 30) != 0,
            hypervisor,
            smep: leaf7.ebx & (1 << 7) != 0,
            smap: leaf7.ebx & (1 << 20) != 0,
            umip: leaf7.ecx & (1 << 2) != 0,
            nx: ext1_edx & (1 << 20) != 0,
            dts_temp_c: read_intel_dts_temp_c(&vendor, hypervisor),
        },
        platform: PlatformDiag {
            com1_present: serial::is_com1_present(),
            hpet_available: hpet::is_available(),
            hpet_hz: if hpet::is_available() {
                hpet::counter_hz()
            } else {
                0
            },
            hpet_ns: if hpet::is_available() {
                hpet::ns_since_boot()
            } else {
                0
            },
            madt_cpu_count: madt.cpu_count,
            lapic_phys_addr: madt.lapic_phys_addr,
            pmm_free_bytes: (pmm::free_frames_count() as u64) * 4096,
            pmm_total_bytes: (pmm::total_frames_count() as u64) * 4096,
            heap_allocated: heap_diag.allocated_bytes as u64,
            heap_total: heap_diag.total_bytes as u64,
            pci_device_count: {
                let mut n = 0usize;
                pci::for_each_device(|_| n += 1);
                n
            },
        },
    }
}

fn print_flag(name: &str, on: bool) {
    if on {
        serial::print(" ");
        serial::print(name);
    }
}

/// Emit a structured `[HWDIAG]` report over serial (and in-memory `kmsg`).
pub fn dump_serial_report() {
    let r = collect();
    serial::print("[HWDIAG] CPU: ");
    serial::print(ascii_trimmed(&r.cpu.brand));
    serial::print(" (");
    serial::print(ascii_trimmed(&r.cpu.vendor));
    serial::println(if r.cpu.hypervisor {
        ", hypervisor)"
    } else {
        ", bare-metal)"
    });

    serial::print("[HWDIAG] Features:");
    print_flag("sse2", r.cpu.sse2);
    print_flag("sse4.2", r.cpu.sse4_2);
    print_flag("avx", r.cpu.avx);
    print_flag("x2apic", r.cpu.x2apic);
    print_flag("tsc-dl", r.cpu.tsc_deadline);
    print_flag("clflush", r.cpu.clflush);
    print_flag("rdrand", r.cpu.rdrand);
    print_flag("smep", r.cpu.smep);
    print_flag("smap", r.cpu.smap);
    print_flag("umip", r.cpu.umip);
    print_flag("nx", r.cpu.nx);
    serial::println("");

    if let Some(temp) = r.cpu.dts_temp_c {
        serial::print("[HWDIAG] CPU Temp (Intel DTS): ");
        if temp < 0 {
            serial::print("-");
            serial::print_u64((-temp) as u64);
        } else {
            serial::print_u64(temp as u64);
        }
        serial::println(" C");
    }

    serial::print("[HWDIAG] ACPI CPUs=");
    serial::print_u64(r.platform.madt_cpu_count as u64);
    serial::print(" LAPIC=0x");
    serial::print_hex(r.platform.lapic_phys_addr);
    serial::print(" COM1=");
    serial::print(if r.platform.com1_present { "yes" } else { "no" });
    serial::print(" HPET=");
    if r.platform.hpet_available {
        serial::print_u64(r.platform.hpet_hz);
        serial::print("Hz");
    } else {
        serial::print("no");
    }
    serial::print(" PCI=");
    serial::print_u64(r.platform.pci_device_count as u64);
    serial::println("");

    serial::print("[HWDIAG] PMM free=");
    serial::print_u64(r.platform.pmm_free_bytes / (1024 * 1024));
    serial::print("MB / ");
    serial::print_u64(r.platform.pmm_total_bytes / (1024 * 1024));
    serial::print("MB | Heap=");
    serial::print_u64(r.platform.heap_allocated / 1024);
    serial::print("KB / ");
    serial::print_u64(r.platform.heap_total / 1024);
    serial::println("KB");
}
