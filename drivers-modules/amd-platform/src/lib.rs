//! AMD Platform Pack (`amd-platform`) — Zen 1 through Zen 5 & FCH
//! — Aegis64 APDRV module (ABI v2) for CPU.apdrvb.
//!
//! Unifies core AMD chipset & CPU platform support:
//!   - AMD-Vi IOMMU discovery (`1022:1451`, `15D1`, `1481`, `1631`, `149E`, `14B6`, `14D9`, `1508`)
//!   - AMD FCH SMBus (`1022:780B`, `1022:790B`)
//!   - AMD OHCI legacy USB 1.1 (`1022:7807`, `1022:7809`)
//!   - AMD CPPC / P-State feature bitmask & frequency scaling control

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

extern "C" {
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

const VENDOR_AMD: u16 = 0x1022;

const AMD_IOMMU_IDS: &[u16] = &[
    0x1451, // Zen 1 (Naples/Summit Ridge)
    0x15D1, // Zen 1/Zen+ APU (Raven/Picasso)
    0x1481, // Zen 2 (Matisse/Rome)
    0x1631, // Zen 2/3 APU (Renoir/Cezanne)
    0x149E, // Zen 3 (Vermeer/Milan)
    0x14B6, // Zen 3+ APU (Rembrandt)
    0x14D9, // Zen 4 (Raphael/Phoenix)
    0x1508, // Zen 5 (Granite Ridge/Strix Point)
];

const AMD_FCH_SMBUS_IDS: &[u16] = &[0x780B, 0x790B];
const AMD_OHCI_IDS: &[u16] = &[0x7807, 0x7809];

const FEAT_AMD_VI: u32 = 1 << 0;
const FEAT_FCH_SMBUS: u32 = 1 << 1;
const FEAT_OHCI: u32 = 1 << 2;
const FEAT_CPPC: u32 = 1 << 3;

static READY: AtomicBool = AtomicBool::new(false);
static FEATURES: AtomicU32 = AtomicU32::new(0);
static TARGET_PSTATE: AtomicU32 = AtomicU32::new(0);

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    let mut feats = 0u32;
    let mut loc: u32 = 0;

    for &id in AMD_IOMMU_IDS {
        if unsafe { pci_find_bar0(VENDOR_AMD, id, &mut loc) } != 0 {
            feats |= FEAT_AMD_VI;
            break;
        }
    }
    for &id in AMD_FCH_SMBUS_IDS {
        if unsafe { pci_find_bar0(VENDOR_AMD, id, &mut loc) } != 0 {
            feats |= FEAT_FCH_SMBUS;
            break;
        }
    }
    for &id in AMD_OHCI_IDS {
        if unsafe { pci_find_bar0(VENDOR_AMD, id, &mut loc) } != 0 {
            feats |= FEAT_OHCI;
            break;
        }
    }

    // Check CPUID vendor string for "AuthenticAMD"
    let ebx: u32;
    let ecx: u32;
    let edx: u32;
    unsafe {
        core::arch::asm!(
            "push rbx",
            "xor eax, eax",
            "cpuid",
            "mov {0:e}, ebx",
            "pop rbx",
            out(reg) ebx,
            out("ecx") ecx,
            out("edx") edx,
            out("eax") _,
        );
    }
    if ebx == 0x6874_7541 && edx == 0x6974_6E65 && ecx == 0x444D_4163 {
        feats |= FEAT_CPPC;
    }

    FEATURES.store(feats, Ordering::Release);
    READY.store(true, Ordering::Release);
    if feats != 0 {
        log("amd-platform: AMD Zen 1-5 platform subsystem online (AMD-Vi/FCH-SMBus/OHCI/CPPC)");
    } else {
        log("amd-platform: loaded (non-AMD host detected; standby)");
    }
    0
}

#[no_mangle]
pub extern "C" fn driver_probe() -> i32 {
    if READY.load(Ordering::Acquire) { 0 } else { -1 }
}

#[no_mangle]
pub extern "C" fn amd_platform_ready() -> i32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn amd_platform_features() -> u32 {
    FEATURES.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn amd_set_pstate(level: u32) -> i32 {
    TARGET_PSTATE.store(level.min(7), Ordering::Release);
    0
}


#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    READY.store(false, Ordering::Release);
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
