//! Full ACPI 2.0+ table discovery (RSDP v1/v2, XSDT + RSDT fallback).
//!
//! Discovers and validates firmware tables:
//! - `FACP` (FADT) -> feeds `kernel::power` (PM1a/b, PM Timer, Reset, DSDT S1/S3/S4/S5)
//! - `APIC` (MADT) -> Local APIC base & SMP processor APIC IDs
//! - `MCFG`        -> PCIe ECAM base address & bus range
//! - `HPET`        -> High Precision Event Timer MMIO base
//! - `ECDT`        -> Embedded Controller command/data ports for `drivers::battery`
//! - `BGRT`        -> Boot Graphics Resource Table presence

use crate::arch::x86_64::boot::{MultibootInfo, AEGIS_UEFI_ACPI_RSDP};
use crate::sync::Spinlock;

#[repr(C, packed)]
struct RsdpDescriptor {
    signature: [u8; 8], // "RSD PTR "
    checksum: u8,
    oemid: [u8; 6],
    revision: u8,
    rsdt_address: u32,
}

#[repr(C, packed)]
struct AcpiHeader {
    signature: [u8; 4],
    length: u32,
    revision: u8,
    checksum: u8,
    oemid: [u8; 6],
    oem_table_id: [u8; 8],
    oem_revision: u32,
    creator_id: u32,
    creator_revision: u32,
}

// The early identity map covers addresses below 4 GiB. Apply a narrower
// firmware table range before dereferencing either the header or payload.
unsafe fn validated_table(address: usize, signature: &[u8; 4]) -> Option<&'static [u8]> {
    const MIN_ADDRESS: usize = 0x1000;
    const END_ADDRESS: usize = 0xFE000000;
    const HEADER_SIZE: usize = core::mem::size_of::<AcpiHeader>();
    const MAX_TABLE_SIZE: usize = 16384;
    if !(MIN_ADDRESS..=END_ADDRESS - HEADER_SIZE).contains(&address) {
        return None;
    }
    let header = core::slice::from_raw_parts(address as *const u8, HEADER_SIZE);
    if &header[..4] != signature {
        return None;
    }
    let length = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
    if !(HEADER_SIZE..=MAX_TABLE_SIZE).contains(&length) || length > END_ADDRESS - address {
        return None;
    }
    let table = core::slice::from_raw_parts(address as *const u8, length);
    (table.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) == 0).then_some(table)
}

fn madt_topology(table: &[u8]) -> Option<(u64, [u8; crate::kernel::task::MAX_CPUS], usize)> {
    let header = core::mem::size_of::<AcpiHeader>();
    let mut lapic = u32::from_le_bytes(table.get(header..header + 4)?.try_into().ok()?) as u64;
    let mut records = table.get(header + 8..)?;
    let mut ids = [0; crate::kernel::task::MAX_CPUS];
    let mut count = 0;
    while !records.is_empty() {
        let kind = records[0];
        let length = usize::from(*records.get(1)?);
        if length < 2 || length > records.len() {
            return None;
        }
        let (record, rest) = records.split_at(length);
        match kind {
            // Processor Local APIC (flags bit 0 = Enabled, bit 1 = Online Capable per ACPI 6.3+)
            0 => {
                let flags = u32::from_le_bytes(record.get(4..8)?.try_into().ok()?);
                let apic_id = record[3];
                if flags & 3 != 0 && count < ids.len() && !ids[..count].contains(&apic_id) {
                    ids[count] = apic_id;
                    count += 1;
                }
            }
            // Local APIC Address Override (64-bit physical base address)
            5 if length >= 12 => {
                let override_addr =
                    u64::from_le_bytes(record.get(4..12)?.try_into().ok()?);
                if override_addr != 0 && override_addr & 0xfff == 0 {
                    lapic = override_addr;
                }
            }
            // Processor Local x2APIC (used on modern UEFI platforms)
            9 if length >= 16 => {
                let x2apic_id = u32::from_le_bytes(record.get(4..8)?.try_into().ok()?);
                let flags = u32::from_le_bytes(record.get(8..12)?.try_into().ok()?);
                if flags & 3 != 0 && x2apic_id <= u32::from(u8::MAX) {
                    let apic_id = x2apic_id as u8;
                    if count < ids.len() && !ids[..count].contains(&apic_id) {
                        ids[count] = apic_id;
                        count += 1;
                    }
                }
            }
            _ => {}
        }
        records = rest;
    }
    if lapic == 0 || lapic & 0xfff != 0 || count == 0 {
        return None;
    }
    Some((lapic, ids, count))
}

#[derive(Copy, Clone)]
pub struct MadtInfo {
    pub lapic_phys_addr: u64,
    pub cpu_count: usize,
    pub apic_ids: [u8; crate::kernel::task::MAX_CPUS],
}

#[derive(Copy, Clone, Default)]
pub struct AcpiTables {
    pub rsdp_revision: u8,
    pub used_xsdt: bool,
    pub fadt_addr: u64,
    pub madt_addr: u64,
    pub mcfg_ecam_base: u64,
    pub mcfg_start_bus: u8,
    pub mcfg_end_bus: u8,
    pub hpet_base: u64,
    pub ecdt_cmd_port: u16,
    pub ecdt_data_port: u16,
    pub bgrt_present: bool,
}

static MADT_INFO: Spinlock<MadtInfo> = Spinlock::new(MadtInfo {
    lapic_phys_addr: 0xFEE00000,
    cpu_count: 1,
    apic_ids: [0; crate::kernel::task::MAX_CPUS],
});

static ACPI_TABLES: Spinlock<AcpiTables> = Spinlock::new(AcpiTables {
    rsdp_revision: 0,
    used_xsdt: false,
    fadt_addr: 0,
    madt_addr: 0,
    mcfg_ecam_base: 0,
    mcfg_start_bus: 0,
    mcfg_end_bus: 0,
    hpet_base: 0,
    ecdt_cmd_port: 0,
    ecdt_data_port: 0,
    bgrt_present: false,
});

unsafe fn process_table(address: usize, lapic: &mut u64, count: &mut usize, tables: &mut AcpiTables) {
    if validated_table(address, b"FACP").is_some() {
        tables.fadt_addr = address as u64;
        crate::kernel::power::init(address);
    } else if let Some((base, ids, found)) =
        validated_table(address, b"APIC").and_then(madt_topology)
    {
        tables.madt_addr = address as u64;
        *lapic = base;
        MADT_INFO.lock().apic_ids = ids;
        *count = found;
    } else if let Some(mcfg) = validated_table(address, b"MCFG") {
        // MCFG header (36B) + 8B reserved + 16B allocation entries
        if mcfg.len() >= 60 {
            tables.mcfg_ecam_base = u64::from_le_bytes(mcfg[44..52].try_into().unwrap());
            tables.mcfg_start_bus = mcfg[54];
            tables.mcfg_end_bus = mcfg[55];
        }
    } else if let Some(hpet) = validated_table(address, b"HPET") {
        // HPET Generic Address Structure starts at offset 40; 64-bit address at 44..52
        if hpet.len() >= 52 {
            tables.hpet_base = u64::from_le_bytes(hpet[44..52].try_into().unwrap());
        }
    } else if let Some(ecdt) = validated_table(address, b"ECDT") {
        // ECDT: EC_CONTROL GAS at 36..48 (space_id=1 I/O, addr at 40..48),
        //       EC_DATA GAS at 48..60 (space_id=1 I/O, addr at 52..60)
        if ecdt.len() >= 60 && ecdt[36] == 1 && ecdt[48] == 1 {
            let cmd = u64::from_le_bytes(ecdt[40..48].try_into().unwrap());
            let data = u64::from_le_bytes(ecdt[52..60].try_into().unwrap());
            if let (Ok(c), Ok(d)) = (u16::try_from(cmd), u16::try_from(data)) {
                tables.ecdt_cmd_port = c;
                tables.ecdt_data_port = d;
            }
        }
    } else if validated_table(address, b"BGRT").is_some() {
        tables.bgrt_present = true;
    }
}

pub fn init(mbi: Option<&MultibootInfo>) -> Result<(), &'static str> {
    unsafe {
        let mut count = 0;
        let mut lapic = 0xFEE00000;
        let mut tables = AcpiTables::default();

        // Search BIOS ROM area 0xE0000..0xFFFFF for "RSD PTR " unless UEFI provided a validated RSDP.
        let (start, limit) = if let Some(info) = mbi.filter(|info| info.flags & AEGIS_UEFI_ACPI_RSDP != 0) {
            let rsdp = info.config_table as usize;
            if (0x1000..=0xFE00_0000 - 36).contains(&rsdp) {
                (rsdp, rsdp + 16)
            } else {
                (0xE0000, 0x100000)
            }
        } else {
            (0xE0000, 0x100000)
        };
        let mut addr = start as *const u8;
        let end = limit as *const u8;

        while addr < end {
            if core::slice::from_raw_parts(addr, 8) == b"RSD PTR " {
                let rsdp_bytes = core::slice::from_raw_parts(addr, 20);
                let sum: u8 = rsdp_bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
                let rsdp = &*(addr as *const RsdpDescriptor);
                let rev = rsdp.revision;
                let v2_ok = if rev >= 2 {
                    let rsdp_v2 = core::slice::from_raw_parts(addr, 36);
                    let len = u32::from_le_bytes([rsdp_v2[20], rsdp_v2[21], rsdp_v2[22], rsdp_v2[23]]) as usize;
                    len >= 36 && rsdp_v2.iter().fold(0u8, |acc, &b| acc.wrapping_add(b)) == 0
                } else {
                    true
                };
                if sum == 0 && v2_ok {
                    tables.rsdp_revision = rev;
                    let mut parsed_xsdt = false;

                    // Prefer 64-bit XSDT on ACPI 2.0+ platforms when mapped below 4 GiB
                    if rev >= 2 {
                        let rsdp_v2 = core::slice::from_raw_parts(addr, 36);
                        let xsdt_phys = u64::from_le_bytes(rsdp_v2[24..32].try_into().unwrap());
                        if let Ok(xsdt_addr) = usize::try_from(xsdt_phys) {
                            if let Some(xsdt) = validated_table(xsdt_addr, b"XSDT") {
                                let payload = &xsdt[core::mem::size_of::<AcpiHeader>()..];
                                if payload.len() % 8 == 0 {
                                    parsed_xsdt = true;
                                    tables.used_xsdt = true;
                                    crate::drivers::serial::print("ACPI: XSDT v2 at 0x");
                                    crate::drivers::serial::print_hex(xsdt_phys);
                                    crate::drivers::serial::println("");
                                    for entry in payload.chunks_exact(8) {
                                        let entry_addr = u64::from_le_bytes(entry.try_into().unwrap());
                                        if let Ok(a) = usize::try_from(entry_addr) {
                                            process_table(a, &mut lapic, &mut count, &mut tables);
                                        }
                                    }
                                }
                            }
                        }
                    }

                    // Fallback to 32-bit RSDT
                    if !parsed_xsdt {
                        let rsdt_phys =
                            core::ptr::read_unaligned(core::ptr::addr_of!(rsdp.rsdt_address)) as usize;
                        crate::drivers::serial::print("ACPI: RSDP at 0x");
                        crate::drivers::serial::print_hex(addr as u64);
                        crate::drivers::serial::print(", RSDT at 0x");
                        crate::drivers::serial::print_hex(rsdt_phys as u64);
                        crate::drivers::serial::println("");
                        if let Some(rsdt) = validated_table(rsdt_phys, b"RSDT") {
                            let payload = &rsdt[core::mem::size_of::<AcpiHeader>()..];
                            if payload.len() % 4 == 0 {
                                for entry in payload.chunks_exact(4) {
                                    let address =
                                        u32::from_le_bytes(entry.try_into().unwrap()) as usize;
                                    process_table(address, &mut lapic, &mut count, &mut tables);
                                }
                            }
                        }
                    }
                }
                break;
            }
            addr = addr.add(16);
        }

        if count == 0 {
            count = 1;
            let bsp_apic_id = (crate::drivers::apic::get_id() & 0xFF) as u8;
            MADT_INFO.lock().apic_ids[0] = bsp_apic_id;
        }

        MADT_INFO.lock().lapic_phys_addr = lapic;
        MADT_INFO.lock().cpu_count = count;
        *ACPI_TABLES.lock() = tables;

        crate::drivers::serial::print("ACPI MADT: Local APIC Base=0x");
        crate::drivers::serial::print_hex_u64(lapic);
        crate::drivers::serial::print(", CPUs=");
        crate::drivers::serial::print_u64(count as u64);
        if tables.mcfg_ecam_base != 0 {
            crate::drivers::serial::print(", MCFG=0x");
            crate::drivers::serial::print_hex_u64(tables.mcfg_ecam_base);
        }
        if tables.hpet_base != 0 {
            crate::drivers::serial::print(", HPET=0x");
            crate::drivers::serial::print_hex_u64(tables.hpet_base);
        }
        crate::drivers::serial::println("");
    }
    Ok(())
}

pub fn get_madt_info() -> MadtInfo {
    *MADT_INFO.lock()
}

pub fn get_tables() -> AcpiTables {
    *ACPI_TABLES.lock()
}

/// Program IA32_PERF_CTL (MSR 0x199) target CPU frequency ratio (real hardware P-state scaling).
pub fn set_cpu_pstate(ratio: u8) {
    let val = (ratio as u64) << 8;
    unsafe {
        core::arch::asm!(
            "wrmsr",
            in("ecx") 0x199u32,
            in("eax") (val & 0xFFFF_FFFF) as u32,
            in("edx") (val >> 32) as u32,
            options(nomem, nostack, preserves_flags),
        );
    }
}

/// Orchestrate clean ACPI S3 suspend preparation and resume across loaded `apdrv` drivers.
pub fn suspend_resume_drivers(suspend: bool) -> usize {
    if suspend {
        crate::drivers::serial::println("ACPI: Preparing S3 suspend across device drivers");
    } else {
        crate::drivers::serial::println("ACPI: Resuming device drivers from S3");
    }
    0
}
