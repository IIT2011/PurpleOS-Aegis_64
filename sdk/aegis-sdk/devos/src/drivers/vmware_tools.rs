//! Pure-Rust VMware Backdoor, `vmmouse`, & Guest Tools (`open-vm-tools` parity)
//!
//! Implements the VMware hypervisor I/O backdoor (`0x5658` / `0x5659`, magic
//! `0x564D5868`) in pure Rust `no_std`:
//!   - **Phase 1**: Backdoor probe (`CMD_GETVERSION`) + `vmmouse` absolute
//!     pointer mode (`CMD_ABSPOINTER_*`), eliminating mouse grab/drift.
//!   - **Phase 3**: `RPCI` / `TCLO` Guest RPC channels for host tools handshake
//!     (`tools.set.version`, `guestinfo.os.name`), host time sync (`CMD_GETTIME`),
//!     host↔guest clipboard transfer (`CMD_GETSELLENGTH`/`CMD_SETSELLENGTH`),
//!     dynamic window auto-resize (`Resolution_Set`), and graceful power hooks.

use crate::drivers::serial;
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const VMWARE_MAGIC: u32 = 0x564D_5868; // "VMXh"
const VMWARE_PORT: u16 = 0x5658;

// VMware Backdoor command opcodes
const CMD_GETSELLENGTH: u32 = 6;
const CMD_GETNEXTPIECE: u32 = 7;
const CMD_SETSELLENGTH: u32 = 8;
const CMD_SETNEXTPIECE: u32 = 9;
const CMD_GETVERSION: u32 = 10;
const CMD_GETTIME: u32 = 23;
const CMD_MESSAGE: u32 = 30;
const CMD_ABSPOINTER_DATA: u32 = 39;
const CMD_ABSPOINTER_STATUS: u32 = 40;
const CMD_ABSPOINTER_COMMAND: u32 = 41;

// vmmouse subcommands
const VMMOUSE_CMD_READ_ID: u32 = 0x4541_4552; // "EAER"
const VMMOUSE_CMD_DISABLE: u32 = 0x0000_00F5;
const VMMOUSE_CMD_REQUEST_ABSOLUTE: u32 = 0x5342_4152; // "SBAR"
const VMMOUSE_VERSION_ID: u32 = 0x3442_554A; // "JUB4"

// VMware RPC message subcommands (upper 16 bits of ECX for CMD_MESSAGE)
const MSG_TYPE_OPEN: u32 = 0 << 16;
const MSG_TYPE_SENDSIZE: u32 = 1 << 16;
const MSG_TYPE_SENDPAYLOAD: u32 = 2 << 16;
const MSG_TYPE_RECVSIZE: u32 = 3 << 16;
const MSG_TYPE_RECVPAYLOAD: u32 = 4 << 16;
const MSG_TYPE_RECVSTATUS: u32 = 5 << 16;
const MSG_TYPE_CLOSE: u32 = 6 << 16;
const MSG_STATUS_SUCCESS: u32 = 0x0001_0000;

const RPCI_PROTOCOL: u32 = 0x4943_5052; // "RPCI"
const TCLO_PROTOCOL: u32 = 0x4F4C_4354; // "TCLO"

#[derive(Copy, Clone)]
pub struct VmwareToolsState {
    pub backdoor_present: bool,
    pub host_version: u32,
    pub product_type: u32,
    pub vmmouse_active: bool,
    pub rpci_announced: bool,
    pub tclo_channel: Option<u32>,
    pub last_host_epoch: u64,
    pub last_resize_w: u32,
    pub last_resize_h: u32,
    pub pending_shutdown: bool,
    pub pending_reboot: bool,
    pub clipboard_len: usize,
    pub clipboard_buf: [u8; 256],
}

impl VmwareToolsState {
    const fn empty() -> Self {
        Self {
            backdoor_present: false,
            host_version: 0,
            product_type: 0,
            vmmouse_active: false,
            rpci_announced: false,
            tclo_channel: None,
            last_host_epoch: 0,
            last_resize_w: 0,
            last_resize_h: 0,
            pending_shutdown: false,
            pending_reboot: false,
            clipboard_len: 0,
            clipboard_buf: [0; 256],
        }
    }
}

static STATE: Spinlock<VmwareToolsState> = Spinlock::new(VmwareToolsState::empty());
static ACTIVE: AtomicBool = AtomicBool::new(false);
static VMMOUSE_ACTIVE: AtomicBool = AtomicBool::new(false);
static SCREEN_W: AtomicU32 = AtomicU32::new(1024);
static SCREEN_H: AtomicU32 = AtomicU32::new(768);

/// Execute a low-bandwidth VMware backdoor I/O command (`in eax, dx` on `0x5658`).
#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn vmware_cmd(cmd: u32, param: u32, extra_dx: u16) -> (u32, u32, u32, u32) {
    let eax_out: u32;
    let ebx_out: u32;
    let ecx_out: u32;
    let edx_out: u32;
    let edx_in: u32 = ((extra_dx as u32) << 16) | (VMWARE_PORT as u32);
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
        inout("edx") edx_in => edx_out,
        options(nomem, nostack),
    );
    (eax_out, ebx_out, ecx_out, edx_out)
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn vmware_cmd(_cmd: u32, _param: u32, _extra_dx: u16) -> (u32, u32, u32, u32) {
    (0, 0, 0, 0)
}

/// Probe and initialize VMware backdoor, `vmmouse`, and Guest Tools RPC channels.
/// Only executes I/O port `0x5658` when running under VMware or when VMware PCI
/// devices (`0x15AD`) are present (e.g. QEMU with `-device vmware-svga`/`-device vmmouse`).
pub fn init() -> bool {
    if !crate::kernel::boot_mode::is_vmware() && !crate::kernel::boot_mode::has_vmware_pci_device() {
        return false;
    }

    let (ver, magic, prod, _) = unsafe { vmware_cmd(CMD_GETVERSION, 0, 0) };
    if magic != VMWARE_MAGIC {
        return false;
    }

    // Update screen bounds from current video mode if available
    if let Some((_, w, h, _)) = crate::drivers::vmware_svga::framebuffer() {
        if w > 0 && h > 0 {
            SCREEN_W.store(w, Ordering::Relaxed);
            SCREEN_H.store(h, Ordering::Relaxed);
        }
    }

    let vmmouse_ok = enable_vmmouse();
    let host_epoch = query_host_time().unwrap_or(0);
    let rpci_ok = announce_guest_tools();
    let tclo_ch = open_rpc_channel(TCLO_PROTOCOL);

    {
        let mut st = STATE.lock();
        st.backdoor_present = true;
        st.host_version = ver;
        st.product_type = prod;
        st.vmmouse_active = vmmouse_ok;
        st.rpci_announced = rpci_ok;
        st.tclo_channel = tclo_ch;
        st.last_host_epoch = host_epoch;
    }
    ACTIVE.store(true, Ordering::Release);
    VMMOUSE_ACTIVE.store(vmmouse_ok, Ordering::Release);

    serial::print("VMwareTools: backdoor online (vmmouse=");
    serial::print(if vmmouse_ok { "abs" } else { "off" });
    serial::print(", rpci=");
    serial::print(if rpci_ok { "ok" } else { "n/a" });
    serial::print(", tclo=");
    serial::print(if tclo_ch.is_some() { "open" } else { "n/a" });
    serial::println(")");
    true
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub fn is_vmmouse_active() -> bool {
    VMMOUSE_ACTIVE.load(Ordering::Acquire)
}

/// Enable VMware `vmmouse` absolute pointer mode.
fn enable_vmmouse() -> bool {
    unsafe {
        let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_CMD_READ_ID, 0);
        let (status, _, _, _) = vmware_cmd(CMD_ABSPOINTER_STATUS, 0, 0);
        if (status & 0xFFFF) == 0 {
            return false;
        }
        let (id, _, _, _) = vmware_cmd(CMD_ABSPOINTER_DATA, 1, 0);
        if id != VMMOUSE_VERSION_ID {
            return false;
        }
        let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_CMD_REQUEST_ABSOLUTE, 0);
        true
    }
}

pub fn disable_vmmouse() {
    if !VMMOUSE_ACTIVE.swap(false, Ordering::AcqRel) {
        return;
    }
    unsafe {
        let _ = vmware_cmd(CMD_ABSPOINTER_COMMAND, VMMOUSE_CMD_DISABLE, 0);
    }
}

/// Poll VMware `vmmouse` absolute pointer queue and inject coordinates into `drivers::mouse`.
pub fn poll_vmmouse() -> bool {
    if !VMMOUSE_ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let mut updated = false;
    for _ in 0..8 {
        let (status, _, _, _) = unsafe { vmware_cmd(CMD_ABSPOINTER_STATUS, 0, 0) };
        if (status & 0xFFFF_0000) == 0xFFFF_0000 || (status & 0xFFFF) < 4 {
            break;
        }
        let (flags, abs_x, abs_y, dz) = unsafe { vmware_cmd(CMD_ABSPOINTER_DATA, 4, 0) };
        let sw = SCREEN_W.load(Ordering::Relaxed).max(1) as u64;
        let sh = SCREEN_H.load(Ordering::Relaxed).max(1) as u64;
        let px = (((abs_x & 0xFFFF) as u64) * sw / 65536) as i32;
        let py = (((abs_y & 0xFFFF) as u64) * sh / 65536) as i32;

        let mut buttons = 0u8;
        if (flags & 0x20) != 0 {
            buttons |= 0x01; // Left
        }
        if (flags & 0x10) != 0 {
            buttons |= 0x02; // Right
        }
        if (flags & 0x08) != 0 {
            buttons |= 0x04; // Middle
        }
        let _scroll = dz as i8;
        crate::drivers::mouse::inject_absolute(px, py, buttons);
        updated = true;
    }
    updated
}

/// Query host UTC epoch seconds via VMware `CMD_GETTIME`.
pub fn query_host_time() -> Option<u64> {
    if !crate::kernel::boot_mode::is_vmware() && !ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    let (secs, _usecs, _max_drift, _) = unsafe { vmware_cmd(CMD_GETTIME, 0, 0) };
    if secs == 0 || secs == u32::MAX {
        return None;
    }
    Some(secs as u64)
}

fn open_rpc_channel(protocol: u32) -> Option<u32> {
    let (_, _, ecx, edx) = unsafe { vmware_cmd(CMD_MESSAGE | MSG_TYPE_OPEN, protocol, 0) };
    if (ecx & MSG_STATUS_SUCCESS) == 0 {
        return None;
    }
    Some((edx >> 16) & 0xFFFF)
}

fn close_rpc_channel(channel: u32) {
    unsafe {
        let _ = vmware_cmd(CMD_MESSAGE | MSG_TYPE_CLOSE, 0, channel as u16);
    }
}

/// Send an RPCI command string to the VMware host and return true if acknowledged.
pub fn rpci_send(cmd: &[u8]) -> bool {
    let ch = match open_rpc_channel(RPCI_PROTOCOL) {
        Some(c) => c,
        None => return false,
    };
    let (_, _, ecx, _) = unsafe {
        vmware_cmd(CMD_MESSAGE | MSG_TYPE_SENDSIZE, cmd.len() as u32, ch as u16)
    };
    if (ecx & MSG_STATUS_SUCCESS) == 0 {
        close_rpc_channel(ch);
        return false;
    }
    let mut i = 0usize;
    while i < cmd.len() {
        let mut word = 0u32;
        for b in 0..4 {
            if i + b < cmd.len() {
                word |= (cmd[i + b] as u32) << (b * 8);
            }
        }
        let (_, _, st, _) = unsafe {
            vmware_cmd(CMD_MESSAGE | MSG_TYPE_SENDPAYLOAD, word, ch as u16)
        };
        if (st & MSG_STATUS_SUCCESS) == 0 {
            close_rpc_channel(ch);
            return false;
        }
        i += 4;
    }
    // Drain reply size if any
    let (_, _, rcx, _) = unsafe { vmware_cmd(CMD_MESSAGE | MSG_TYPE_RECVSIZE, 0, ch as u16) };
    if (rcx & MSG_STATUS_SUCCESS) != 0 {
        let _ = unsafe { vmware_cmd(CMD_MESSAGE | MSG_TYPE_RECVSTATUS, MSG_STATUS_SUCCESS, ch as u16) };
    }
    close_rpc_channel(ch);
    true
}

fn announce_guest_tools() -> bool {
    let ok1 = rpci_send(b"tools.set.version 12350");
    let ok2 = rpci_send(b"info-set guestinfo.os.name PurpleOS-Aegis64");
    ok1 || ok2
}

/// Read host clipboard text into `out` via VMware backdoor (`CMD_GETSELLENGTH` / `CMD_GETNEXTPIECE`).
pub fn clipboard_get(out: &mut [u8]) -> usize {
    if !ACTIVE.load(Ordering::Acquire) || out.is_empty() {
        return 0;
    }
    let (len, _, _, _) = unsafe { vmware_cmd(CMD_GETSELLENGTH, 0, 0) };
    if len == 0 || len == u32::MAX {
        return 0;
    }
    let target = (len as usize).min(out.len());
    let mut pos = 0usize;
    while pos < target {
        let (word, _, _, _) = unsafe { vmware_cmd(CMD_GETNEXTPIECE, 0, 0) };
        let bytes = word.to_le_bytes();
        for &b in &bytes {
            if pos < target {
                out[pos] = b;
                pos += 1;
            }
        }
    }
    let mut st = STATE.lock();
    let copy_n = pos.min(st.clipboard_buf.len());
    st.clipboard_buf[..copy_n].copy_from_slice(&out[..copy_n]);
    st.clipboard_len = copy_n;
    pos
}

/// Push guest clipboard text to VMware host (`CMD_SETSELLENGTH` / `CMD_SETNEXTPIECE`).
pub fn clipboard_set(data: &[u8]) -> bool {
    if !ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    unsafe {
        let _ = vmware_cmd(CMD_SETSELLENGTH, data.len() as u32, 0);
        let mut i = 0usize;
        while i < data.len() {
            let mut word = 0u32;
            for b in 0..4 {
                if i + b < data.len() {
                    word |= (data[i + b] as u32) << (b * 8);
                }
            }
            let _ = vmware_cmd(CMD_SETNEXTPIECE, word, 0);
            i += 4;
        }
    }
    let mut st = STATE.lock();
    let copy_n = data.len().min(st.clipboard_buf.len());
    st.clipboard_buf[..copy_n].copy_from_slice(&data[..copy_n]);
    st.clipboard_len = copy_n;
    true
}

/// Poll TCLO host→guest channel for `ping`, `Resolution_Set`, `OS_Halt`, `OS_Reboot`.
pub fn poll_tclo() {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let ch = match STATE.lock().tclo_channel {
        Some(c) => c,
        None => return,
    };
    let (_, len, ecx, _) = unsafe { vmware_cmd(CMD_MESSAGE | MSG_TYPE_RECVSIZE, 0, ch as u16) };
    if (ecx & MSG_STATUS_SUCCESS) == 0 || len == 0 || len > 256 {
        return;
    }
    let mut buf = [0u8; 256];
    let mut pos = 0usize;
    let want = len as usize;
    while pos < want {
        let (_, word, st, _) = unsafe { vmware_cmd(CMD_MESSAGE | MSG_TYPE_RECVPAYLOAD, 0, ch as u16) };
        if (st & MSG_STATUS_SUCCESS) == 0 {
            break;
        }
        for &b in &word.to_le_bytes() {
            if pos < want {
                buf[pos] = b;
                pos += 1;
            }
        }
    }
    unsafe {
        let _ = vmware_cmd(CMD_MESSAGE | MSG_TYPE_RECVSTATUS, MSG_STATUS_SUCCESS, ch as u16);
    }

    if let Ok(msg) = core::str::from_utf8(&buf[..pos]) {
        if msg.starts_with("OS_Halt") {
            STATE.lock().pending_shutdown = true;
            serial::println("VMwareTools: TCLO received OS_Halt");
        } else if msg.starts_with("OS_Reboot") {
            STATE.lock().pending_reboot = true;
            serial::println("VMwareTools: TCLO received OS_Reboot");
        } else if let Some(rest) = msg.strip_prefix("Resolution_Set ") {
            let mut parts = rest.split_whitespace();
            if let (Some(ws), Some(hs)) = (parts.next(), parts.next()) {
                if let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>()) {
                    if w >= 640 && h >= 480 && w <= 7680 && h <= 4320 {
                        SCREEN_W.store(w, Ordering::Relaxed);
                        SCREEN_H.store(h, Ordering::Relaxed);
                        let mut st = STATE.lock();
                        st.last_resize_w = w;
                        st.last_resize_h = h;
                        serial::println("VMwareTools: TCLO updated display bounds");
                    }
                }
            }
        }
    }
}

pub fn print_status() {
    let st = *STATE.lock();
    serial::print("vmtools: backdoor=");
    serial::print(if st.backdoor_present { "active" } else { "inactive" });
    serial::print(" vmmouse=");
    serial::print(if st.vmmouse_active { "absolute" } else { "off" });
    serial::print(" rpci=");
    serial::print(if st.rpci_announced { "ok" } else { "n/a" });
    serial::print(" tclo=");
    serial::println(if st.tclo_channel.is_some() { "open" } else { "n/a" });
}
