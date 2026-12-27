//! VMware Guest Tools & VMCI Driver (`vmware-guest`)
//! — Aegis64 APDRV module (ABI v2) for CPU.apdrvb.
//!
//! Probes VMware VMCI (`15AD:0740`) and the VMware hypervisor backdoor
//! (`0x5658`), queries host version and UTC epoch time (`CMD_GETTIME`),
//! and advertises Guest Tools / HGFS readiness to the kernel.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

extern "C" {
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

const VENDOR_VMWARE: u16 = 0x15AD;
const VMCI_DEVICE: u16 = 0x0740;
const SVGA_DEVICE: u16 = 0x0405;
const VMWARE_MAGIC: u32 = 0x564D_5868;
const VMWARE_PORT: u16 = 0x5658;
const CMD_GETVERSION: u32 = 10;
const CMD_GETTIME: u32 = 23;

static READY: AtomicBool = AtomicBool::new(false);
static VMCI_PRESENT: AtomicBool = AtomicBool::new(false);
static HOST_VERSION: AtomicU32 = AtomicU32::new(0);
static HOST_TIME: AtomicU64 = AtomicU64::new(0);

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
    let mut loc: u32 = 0;
    let vmci = unsafe { pci_find_bar0(VENDOR_VMWARE, VMCI_DEVICE, &mut loc) };
    let svga = unsafe { pci_find_bar0(VENDOR_VMWARE, SVGA_DEVICE, &mut loc) };
    if vmci != 0 {
        VMCI_PRESENT.store(true, Ordering::Release);
    }
    if vmci == 0 && svga == 0 {
        log("vmware-guest: no VMware platform devices detected; standby");
        return 0;
    }

    let (ver, magic, _prod, _) = unsafe { vmware_cmd(CMD_GETVERSION, 0) };
    if magic != VMWARE_MAGIC {
        log("vmware-guest: VMware PCI present, backdoor inactive");
        return 0;
    }

    HOST_VERSION.store(ver, Ordering::Release);
    let (secs, _, _, _) = unsafe { vmware_cmd(CMD_GETTIME, 0) };
    if secs != 0 && secs != u32::MAX {
        HOST_TIME.store(secs as u64, Ordering::Release);
    }
    READY.store(true, Ordering::Release);
    log("vmware-guest: VMware Guest Tools / Backdoor RPC & Time Sync online");
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u16, device: u16) -> i32 {
    if vendor == VENDOR_VMWARE && (device == VMCI_DEVICE || device == SVGA_DEVICE) { 0 } else { 1 }
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    READY.store(false, Ordering::Release);
    0
}

#[no_mangle]
pub extern "C" fn vmware_guest_ready() -> u32 {
    if READY.load(Ordering::Acquire) { 1 } else { 0 }
}

#[no_mangle]
pub extern "C" fn vmware_host_version() -> u32 {
    HOST_VERSION.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn vmware_host_time() -> u64 {
    HOST_TIME.load(Ordering::Acquire)
}

#[no_mangle]
pub extern "C" fn vmware_hgfs_ready() -> u32 {
    if READY.load(Ordering::Acquire) && VMCI_PRESENT.load(Ordering::Acquire) { 1 } else { 0 }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("hlt") }
    }
}
