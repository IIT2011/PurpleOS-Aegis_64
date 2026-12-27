//! VMware `vmmouse` Absolute Pointer Driver (`vmware-vmmouse`)
//! — Aegis64 APDRV module (ABI v2) for Input.apdrvb.
//!
//! Uses the VMware I/O backdoor (`0x5658`, magic `VMXh`) to negotiate
//! `vmmouse` absolute pointer mode (`VMMOUSE_CMD_REQUEST_ABSOLUTE`) so
//! cursor movement inside VMware Workstation/Fusion/ESXi is seamless.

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

const VENDOR_VMWARE: u16 = 0x15AD;
const VMWARE_SVGA_DEV: u16 = 0x0405;
const VMWARE_MAGIC: u32 = 0x564D_5868;
const VMWARE_PORT: u16 = 0x5658;
const CMD_GETVERSION: u32 = 10;
const CMD_ABSPOINTER_DATA: u32 = 39;
const CMD_ABSPOINTER_STATUS: u32 = 40;
const CMD_ABSPOINTER_COMMAND: u32 = 41;
const VMMOUSE_CMD_READ_ID: u32 = 0x4541_4552;
const VMMOUSE_CMD_DISABLE: u32 = 0x0000_00F5;
const VMMOUSE_CMD_REQUEST_ABSOLUTE: u32 = 0x5342_4152;
const VMMOUSE_VERSION_ID: u32 = 0x3442_554A;

static READY: AtomicBool = AtomicBool::new(false);
static LAST_XY: AtomicU32 = AtomicU32::new(0);

#[inline]
unsafe fn vmware_cmd(cmd: u32, param: u32) -> (u32, u32, u32, u32) {
    let eax_out: u32;
    let ebx_out: u32;
    let ecx_out: u32;
    let edx_out: u32;
    core::arch::asm!(
        "push rbx",
        "mov ebx, {param:e}",
        "in eax, dx",
        "mov {ebx_out:e}, ebx",
        "pop rbx",
        param = in(reg) param,
        ebx_out = out(reg) ebx_out,
        inout("eax") VMWARE_MAGIC => eax_out,
        inout("ecx") cmd => ecx_out,
        inout("edx") (VMWARE_PORT as u32) => edx_out,
        options(nomem, nostack),
    );
    (eax_out, ebx_out, ecx_out, edx_out)
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    // Only touch port 0x5658 when a VMware PCI device (e.g. SVGA-II 15AD:0405) is present.
    let mut loc: u32 = 0;
    let svga_bar = unsafe { pci_find_bar0(VENDOR_VMWARE, VMWARE_SVGA_DEV, &mut loc) };
    if svga_bar == 0 {
        log("vmware-vmmouse: no VMware PCI device detected; standby");
        return 0;
    }

    let (_ver, magic, _prod, _) = unsafe { vmware_cmd(CMD_GETVERSION, 0) };
    if magic != VMWARE_MAGIC {
        log("vmware-vmmouse: VMware backdoor not active; standby");
        return 0;
    }

    unsafe {
        let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_CMD_READ_ID);
        let (status, _, _, _) = vmware_cmd(CMD_ABSPOINTER_STATUS, 0);
        if (status & 0xFFFF) > 0 {
            let (id, _, _, _) = vmware_cmd(CMD_ABSPOINTER_DATA, 1);
            if id == VMMOUSE_VERSION_ID {
                let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_CMD_REQUEST_ABSOLUTE);
                READY.store(true, Ordering::Release);
                log("vmware-vmmouse: absolute pointer mode active (seamless cursor)");
                return 0;
            }
        }
    }
    log("vmware-vmmouse: backdoor found, vmmouse queue unavailable");
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u16, device: u16) -> i32 {
    if vendor == VENDOR_VMWARE && device == VMWARE_SVGA_DEV { 0 } else { 1 }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    vmmouse_disable();
    0
}

#[no_mangle]
pub extern "C" fn vmmouse_ready() -> u32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn vmmouse_poll_abs() -> u32 {
    if !READY.load(Ordering::Acquire) {
        return 0;
    }
    let (status, _, _, _) = unsafe { vmware_cmd(CMD_ABSPOINTER_STATUS, 0) };
    if (status & 0xFFFF_0000) == 0xFFFF_0000 || (status & 0xFFFF) < 4 {
        return LAST_XY.load(Ordering::Relaxed);
    }
    let (_flags, x, y, _z) = unsafe { vmware_cmd(CMD_ABSPOINTER_DATA, 4) };
    let packed = ((x & 0xFFFF) << 16) | (y & 0xFFFF);
    LAST_XY.store(packed, Ordering::Relaxed);
    packed
}

#[no_mangle]
pub extern "C" fn vmmouse_disable() -> i32 {
    if READY.swap(false, Ordering::AcqRel) {
        unsafe {
            let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_CMD_DISABLE);
        }
    }
    0
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}
