//! ACPI Power Management, S-States (S1/S3/S4/S5), PM Timer, Fixed-Feature
//! Power/Sleep Buttons, Reset Register, and CPU Thermal Telemetry.

use crate::arch::x86_64::io::{inb, inl, inw, outb, outw};
use crate::sync::Spinlock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Shutdown,
    Restart,
    Suspend,
}

#[derive(Clone, Copy)]
struct Sleep {
    ports: [u16; 2],
    s5_types: Option<[u8; 2]>,
    s3_types: Option<[u8; 2]>,
    s1_types: Option<[u8; 2]>,
    s4_types: Option<[u8; 2]>,
    enable: Option<(u16, u8)>,
    pm1a_evt: u16,
    pm_tmr_port: u16,
    pm_tmr_32bit: bool,
}

#[derive(Clone, Copy)]
struct Platform {
    sleep: Option<Sleep>,
    reset: Option<(u16, u8)>,
}

#[derive(Clone, Copy, Debug)]
pub struct PowerCapabilities {
    pub acpi_ready: bool,
    pub has_s1: bool,
    pub has_s3: bool,
    pub has_s4: bool,
    pub has_s5: bool,
    pub has_reset_reg: bool,
    pub pm_tmr_port: u16,
    pub pm_tmr_32bit: bool,
    pub pm1a_evt_port: u16,
}

static PLATFORM: Spinlock<Platform> = Spinlock::new(Platform {
    sleep: None,
    reset: None,
});

unsafe fn table(address: usize, signature: &[u8; 4], maximum: usize) -> Option<&'static [u8]> {
    if !(0x1000..0xfe00_0000 - 36).contains(&address) {
        return None;
    }
    let header = core::slice::from_raw_parts(address as *const u8, 36);
    let length = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
    if &header[..4] != signature
        || !(36..=maximum).contains(&length)
        || address.checked_add(length)? > 0xfe00_0000
    {
        return None;
    }
    let data = core::slice::from_raw_parts(address as *const u8, length);
    (data.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte)) == 0).then_some(data)
}

fn integer(data: &mut &[u8]) -> Option<u8> {
    let (opcode, rest) = data.split_first()?;
    let (value, width) = match opcode {
        0 | 1 => (*opcode, 0),
        0x0a => (*rest.first()?, 1),
        0x0b | 0x0c | 0x0e => {
            let width = match opcode {
                0x0b => 2,
                0x0c => 4,
                _ => 8,
            };
            let value = rest.get(..width)?;
            if value[1..].iter().any(|&byte| byte != 0) {
                return None;
            }
            (value[0], width)
        }
        _ => return None,
    };
    *data = rest.get(width..)?;
    (value <= 7).then_some(value)
}

/// Generic AML `_Sx_` sleep package parser (works for `_S1_`, `_S3_`, `_S4_`, `_S5_`).
fn sx_types(aml: &[u8], tag: &[u8; 5]) -> Option<[u8; 2]> {
    for offset in 0..aml.len() {
        let Some(name) = aml[offset..].strip_prefix(&[0x08]) else {
            continue;
        };
        let name = name.strip_prefix(b"\\").unwrap_or(name);
        let Some(package) = name.strip_prefix(tag) else {
            continue;
        };
        let lead = *package.first()?;
        let follow = usize::from(lead >> 6);
        let mut length = usize::from(lead & if follow == 0 { 0x3f } else { 0x0f });
        for (index, &byte) in package.get(1..1 + follow)?.iter().enumerate() {
            length |= usize::from(byte) << (4 + 8 * index);
        }
        let mut items = package.get(1 + follow..length)?;
        let (&count, rest) = items.split_first()?;
        if count < 2 {
            continue;
        }
        items = rest;
        if let (Some(a), Some(b)) = (integer(&mut items), integer(&mut items)) {
            return Some([a, b]);
        }
    }
    None
}

pub unsafe fn init(address: usize) {
    let Some(fadt) = table(address, b"FACP", 4096).filter(|fadt| fadt.len() >= 116) else {
        return;
    };
    let word = |offset| u32::from_le_bytes(fadt[offset..offset + 4].try_into().unwrap());
    let flags = word(112);
    let reset = if flags & (1 << 10) != 0 && fadt.len() >= 129 && fadt[116..120] == [1, 8, 0, 1] {
        u16::try_from(u64::from_le_bytes(fadt[120..128].try_into().unwrap()))
            .ok()
            .filter(|&port| port != 0)
            .map(|port| (port, fadt[128]))
    } else {
        None
    };
    let sleep = (|| {
        if flags & (1 << 20) != 0 || fadt[89] < 2 {
            return None;
        }
        let a = u16::try_from(word(64)).ok().filter(|&port| port != 0)?;
        let b = u16::try_from(word(68)).ok()?;
        let pm1a_evt = u16::try_from(word(56)).unwrap_or(0);
        let pm_tmr_port = u16::try_from(word(76)).unwrap_or(0);
        let pm_tmr_32bit = (flags & (1 << 8)) != 0;

        let dsdt = table(word(40) as usize, b"DSDT", 1024 * 1024).or_else(|| {
            let address = u64::from_le_bytes(fadt.get(140..148)?.try_into().ok()?);
            table(usize::try_from(address).ok()?, b"DSDT", 1024 * 1024)
        })?;
        let aml = &dsdt[36..];
        let s5_types = sx_types(aml, b"_S5_\x12");
        let s3_types = sx_types(aml, b"_S3_\x12");
        let s1_types = sx_types(aml, b"_S1_\x12");
        let s4_types = sx_types(aml, b"_S4_\x12");
        let enable = u16::try_from(word(48))
            .ok()
            .filter(|&port| port != 0 && fadt[52] != 0)
            .map(|port| (port, fadt[52]));
        Some(Sleep {
            ports: [a, b],
            s5_types,
            s3_types,
            s1_types,
            s4_types,
            enable,
            pm1a_evt,
            pm_tmr_port,
            pm_tmr_32bit,
        })
    })();
    *PLATFORM.lock() = Platform { sleep, reset };
}

pub fn capabilities() -> PowerCapabilities {
    let p = *PLATFORM.lock();
    match p.sleep {
        Some(s) => PowerCapabilities {
            acpi_ready: true,
            has_s1: s.s1_types.is_some(),
            has_s3: s.s3_types.is_some(),
            has_s4: s.s4_types.is_some(),
            has_s5: s.s5_types.is_some(),
            has_reset_reg: p.reset.is_some(),
            pm_tmr_port: s.pm_tmr_port,
            pm_tmr_32bit: s.pm_tmr_32bit,
            pm1a_evt_port: s.pm1a_evt,
        },
        None => PowerCapabilities {
            acpi_ready: false,
            has_s1: false,
            has_s3: false,
            has_s4: false,
            has_s5: false,
            has_reset_reg: p.reset.is_some(),
            pm_tmr_port: 0,
            pm_tmr_32bit: false,
            pm1a_evt_port: 0,
        },
    }
}

/// Reads the 3.579545 MHz ACPI PM Timer counter when present.
pub fn pm_timer_ticks() -> Option<u32> {
    let s = PLATFORM.lock().sleep?;
    if s.pm_tmr_port == 0 {
        return None;
    }
    let raw = unsafe { inl(s.pm_tmr_port) };
    Some(if s.pm_tmr_32bit { raw } else { raw & 0x00FF_FFFF })
}

/// Polls ACPI PM1a fixed-feature status for a hardware Power Button press (bit 8).
/// Clears the status bit on read and returns true if pressed.
pub fn poll_power_button() -> bool {
    let Some(s) = PLATFORM.lock().sleep else {
        return false;
    };
    if s.pm1a_evt == 0 {
        return false;
    }
    const PWRBTN_STS: u16 = 1 << 8;
    unsafe {
        let sts = inw(s.pm1a_evt);
        if (sts & PWRBTN_STS) != 0 {
            outw(s.pm1a_evt, PWRBTN_STS);
            return true;
        }
    }
    false
}

fn enter_sleep_state(sleep: Sleep, types: [u8; 2]) -> Result<(), &'static str> {
    const SCI_EN: u16 = 1;
    const SLP_EN: u16 = 1 << 13;
    const SLP_TYP: u16 = 7 << 10;
    unsafe {
        if inw(sleep.ports[0]) & SCI_EN == 0 {
            let Some((port, value)) = sleep.enable else {
                return Err("ACPI mode is unavailable");
            };
            outb(port, value);
            for _ in 0..100 {
                if inw(sleep.ports[0]) & SCI_EN != 0 {
                    break;
                }
                crate::drivers::pit::delay_ms(1);
            }
            if inw(sleep.ports[0]) & SCI_EN == 0 {
                return Err("Could not enable ACPI mode");
            }
        }
        let controls = sleep.ports.map(|port| {
            if port == 0 {
                0
            } else {
                inw(port) & !(SLP_TYP | SLP_EN)
            }
        });
        for ((port, kind), control) in sleep.ports.into_iter().zip(types).zip(controls) {
            if port != 0 {
                outw(port, control | (u16::from(kind) << 10) | SLP_EN);
            }
        }
        crate::drivers::pit::delay_ms(100);
        for (port, control) in sleep.ports.into_iter().zip(controls) {
            if port != 0 {
                outw(port, control);
            }
        }
    }
    Ok(())
}

fn shut_down(sleep: Sleep) -> Result<(), &'static str> {
    let types = sleep.s5_types.ok_or("ACPI _S5_ state unavailable")?;
    enter_sleep_state(sleep, types)?;
    Err("Firmware did not power off")
}

fn suspend_platform(sleep: Option<Sleep>) -> Result<(), &'static str> {
    if let Some(s) = sleep {
        if let Some(s1) = s.s1_types {
            crate::drivers::serial::println("Power: entering ACPI S1 standby");
            return enter_sleep_state(s, s1);
        }
    }
    // Safe S0ix / C1 halt fallback when S1/S3 waking vector is unavailable
    crate::drivers::serial::println("Power: entering S0ix/C1 low-power idle");
    cpu_idle_sleep();
    Ok(())
}

fn restart(reset: Option<(u16, u8)>) -> Result<(), &'static str> {
    unsafe {
        if let Some((port, value)) = reset {
            outb(port, value);
            crate::drivers::pit::delay_ms(100);
        }
        for _ in 0..100_000 {
            if inb(0x64) & 2 == 0 {
                outb(0x64, 0xfe);
                crate::drivers::pit::delay_ms(100);
                break;
            }
            core::hint::spin_loop();
        }
    }
    Err("Firmware did not restart")
}

pub fn execute(action: Action) -> Result<(), &'static str> {
    let platform = *PLATFORM.lock();
    if action == Action::Shutdown && platform.sleep.and_then(|s| s.s5_types).is_none() {
        return Err("ACPI shutdown unavailable");
    }
    crate::kernel::storage::with_fs(|fs| {
        fs.sync()?;
        match action {
            Action::Shutdown => {
                crate::drivers::serial::println("Power: disk sync complete; shutting down");
                shut_down(platform.sleep.unwrap())
            }
            Action::Restart => {
                crate::drivers::serial::println("Power: disk sync complete; restarting");
                restart(platform.reset)
            }
            Action::Suspend => {
                crate::drivers::serial::println("Power: disk sync complete; suspending");
                suspend_platform(platform.sleep)
            }
        }
    })
    .unwrap_or(Err("System disk is unavailable"))
}

/// Enters CPU C1 idle state until the next interrupt.
#[inline]
pub fn cpu_idle_sleep() {
    crate::arch::x86_64::cpu::hlt();
}

/// Reads Intel Digital Thermal Sensor package/core temperature in Celsius when supported.
pub fn cpu_thermal_celsius() -> Option<i32> {
    let vendor = crate::arch::x86_64::cpu::cpuid(0, 0);
    if vendor.ebx != 0x756E_6547 || vendor.edx != 0x4965_6E69 || vendor.ecx != 0x6C65_746E {
        return None;
    }
    let feat = crate::arch::x86_64::cpu::cpuid(6, 0);
    if (feat.eax & 1) == 0 {
        return None;
    }
    let therm_status = crate::arch::x86_64::cpu::rdmsr(0x19C);
    if (therm_status & (1 << 31)) == 0 {
        return None;
    }
    let readout = ((therm_status >> 16) & 0x7F) as i32;
    let tj_max_msr = crate::arch::x86_64::cpu::rdmsr(0x1A2);
    let tj_max = ((tj_max_msr >> 16) & 0xFF) as i32;
    let tj = if (50..=125).contains(&tj_max) { tj_max } else { 100 };
    if readout > tj {
        return None;
    }
    Some(tj - readout)
}
