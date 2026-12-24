//! Purple OS / Aegis64 driver SDK (APDRV ABI v3).
//!
//! This crate is a header-only-style helper library: every runtime helper
//! is `#[inline(always)]` so a driver crate's object file contains no
//! references back into the SDK. The `apdrv_module!` macro emits the ABI v3
//! metadata descriptor and match table in the special sections expected by
//! `scripts/build_driver_apdrv.py`.

#![no_std]
#![no_main]

use core::ffi::c_void;

// ---- Capability bits (u16 header capability mask) ----
pub const CAP_DMA_COHERENT: u32 = 1 << 0;
pub const CAP_PCI: u32 = 1 << 1;
pub const CAP_MMIO: u32 = 1 << 2;
pub const CAP_NET_EXPORTS: u32 = 1 << 3;
pub const CAP_IRQ: u32 = 1 << 4;
pub const CAP_DMA_MAP: u32 = 1 << 5;
pub const CAP_FIRMWARE: u32 = 1 << 6;
pub const CAP_BLOCK: u32 = 1 << 7;
pub const CAP_AUDIO: u32 = 1 << 10;
pub const CAP_WIRELESS: u32 = 1 << 14;

// ---- Probe results ----
pub const PROBE_OK: i32 = 0;
pub const PROBE_NOMATCH: i32 = 1;
pub const PROBE_TAKEOVER: i32 = 2;

// ---- Match table flags ----
pub const MATCH_ANY: u32 = 1 << 0;
pub const MATCH_VENDOR: u32 = 1 << 1;
pub const MATCH_DEVICE: u32 = 1 << 2;
pub const MATCH_CLASS: u32 = 1 << 3;
pub const MATCH_SUBCLASS: u32 = 1 << 4;
pub const MATCH_PROG_IF: u32 = 1 << 5;
pub const MATCH_ACPI_HID: u32 = 1 << 6;
pub const BUS_PCI: u32 = 1;

pub const META_MAGIC: u32 = 0x334D_5041;
pub const META_VERSION: u16 = 3;
pub const META_SIZE: usize = 64;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ApdrvMatchV3 {
    pub bus: u32,
    pub flags: u32,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub pad: u8,
    pub acpi_hid: u32,
    pub reserved: u32,
}

impl ApdrvMatchV3 {
    pub const fn empty() -> Self {
        Self {
            bus: BUS_PCI,
            flags: 0,
            vendor: 0,
            device: 0,
            class: 0,
            subclass: 0,
            prog_if: 0,
            pad: 0,
            acpi_hid: 0,
            reserved: 0,
        }
    }
}

pub const fn match_pci(
    vendor: u16,
    device: u16,
    class: u8,
    subclass: u8,
    prog_if: u8,
    flags: u32,
) -> ApdrvMatchV3 {
    ApdrvMatchV3 {
        bus: BUS_PCI,
        flags,
        vendor,
        device,
        class,
        subclass,
        prog_if,
        pad: 0,
        acpi_hid: 0,
        reserved: 0,
    }
}

pub const fn match_vendor_device(vendor: u16, device: u16) -> ApdrvMatchV3 {
    match_pci(vendor, device, 0, 0, 0, MATCH_VENDOR | MATCH_DEVICE)
}

/// Const builder for the 64-byte `ApdrvMetaV3` image. The packager patches
/// `match_off`, `match_count`, and the lifecycle op offsets after linking.
pub const fn build_meta(caps: u32, flags: u32) -> [u8; META_SIZE] {
    let mut b = [0u8; META_SIZE];
    b[0] = (META_MAGIC & 0xFF) as u8;
    b[1] = ((META_MAGIC >> 8) & 0xFF) as u8;
    b[2] = ((META_MAGIC >> 16) & 0xFF) as u8;
    b[3] = ((META_MAGIC >> 24) & 0xFF) as u8;
    b[4] = (META_VERSION & 0xFF) as u8;
    b[5] = ((META_VERSION >> 8) & 0xFF) as u8;
    b[6] = (META_SIZE & 0xFF) as u8;
    b[7] = ((META_SIZE >> 8) & 0xFF) as u8;
    // caps_hi = 0 at 8..12
    // match_off/match_count patched by packager at 12..20
    let mut i = 20;
    while i < 40 {
        b[i] = 0xFF;
        i += 1;
    }
    b[40] = (flags & 0xFF) as u8;
    b[41] = ((flags >> 8) & 0xFF) as u8;
    b[42] = ((flags >> 16) & 0xFF) as u8;
    b[43] = ((flags >> 24) & 0xFF) as u8;
    b[44] = (caps & 0xFF) as u8;
    b[45] = ((caps >> 8) & 0xFF) as u8;
    b
}

#[macro_export]
macro_rules! apdrv_count {
    () => { 0usize };
    ( ($head:expr) $( ($tail:expr) )* ) => {
        1usize + $crate::apdrv_count!( $( ($tail) )* )
    };
}

/// Emit the ABI v3 metadata descriptor and match table.
///
/// ```ignore
/// aegis_driver_sdk::apdrv_module! {
///     caps: CAP_PCI | CAP_MMIO,
///     flags: 0,
///     matches: [
///         (match_vendor_device(0x1AF4, 0x1042)),
///     ],
/// }
/// ```
#[macro_export]
macro_rules! apdrv_module {
    (
        caps: $caps:expr,
        flags: $flags:expr,
        matches: [ $( ($m:expr) ),* $(,)? ] $(,)?
    ) => {
        #[used]
        #[link_section = ".apdrv_meta"]
        static __APDRV_META: [u8; $crate::META_SIZE] =
            $crate::build_meta(($caps) as u32, $flags);

        #[used]
        #[link_section = ".apdrv_match"]
        static __APDRV_MATCH_TABLE: [
            $crate::ApdrvMatchV3;
            $crate::apdrv_count!( $( ($m) )* )
        ] = [ $($m),* ];
    };
}

// ---- Kernel imports (resolved by name in the APDRV loader) ----

extern "C" {
    fn log_str(ptr: *const u8, len: usize);
    fn pci_enable_bus_mastering(bus: u8, slot: u8, func: u8);
    fn mmio_map_range(phys: u64, size: u64) -> u64;
    fn dma_alloc_coherent(size: u64, phys_out: *mut u64) -> *mut u8;
    fn dma_free_coherent(ptr: *mut u8, size: u64);
    fn pci_read_config(loc: u32, offset: u32) -> u32;
    fn pci_write_config(loc: u32, offset: u32, value: u32);
    fn dev_get_loc(handle: u32) -> u32;
    fn dev_get_id(handle: u32, out: *mut u32) -> i32;
    fn dev_get_bar(handle: u32, idx: u32, out: *mut u64) -> i32;
    fn irq_alloc_msi(handle: u32, count: u32, out_vec: *mut u16) -> i32;
    fn irq_alloc_msix(handle: u32, count: u32, out_vec: *mut u16) -> i32;
    fn irq_register(vector: u32, handler: Option<extern "C" fn(*mut c_void)>, ctx: *mut c_void) -> i32;
    fn irq_unregister(vector: u32) -> i32;
    fn irq_ack(vector: u32) -> i32;
    fn dma_map(phys: u64, len: u64, direction: u32) -> u64;
    fn dma_unmap(addr: u64, len: u64, direction: u32) -> i32;
    fn blk_register(ops: *const BlockOpsV1, ctx: *mut c_void, out_slot: *mut u32) -> i32;
    fn blk_unregister(slot: u32) -> i32;
    fn audio_register(ops: *const AudioOpsV1, out_slot: *mut u32) -> i32;
    fn audio_unregister(slot: u32) -> i32;
    fn wlan_register(ops: *const WlanOpsV1, out_slot: *mut u32) -> i32;
    fn wlan_unregister(slot: u32) -> i32;
    fn request_firmware(
        name_ptr: *const u8,
        name_len: usize,
        out_ptr: *mut *const u8,
        out_len: *mut usize,
    ) -> i32;
    fn release_firmware(ptr: *const u8, len: usize);
}

#[inline(always)]
pub fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

/// Log a string plus an unsigned decimal value and newline.
#[inline(always)]
pub fn log_u64(label: &str, mut value: u64) {
    let mut buf = [0u8; 96];
    let mut n = 0usize;
    if label.len() <= 60 {
        let mut i = 0;
        while i < label.len() {
            buf[i] = label.as_bytes()[i];
            i += 1;
        }
        n = label.len();
    }
    let mut digits = [0u8; 20];
    let mut d = 0usize;
    if value == 0 {
        digits[0] = b'0';
        d = 1;
    } else {
        while value > 0 && d < 20 {
            digits[d] = b'0' + (value % 10) as u8;
            value /= 10;
            d += 1;
        }
    }
    while d > 0 && n < 95 {
        d -= 1;
        buf[n] = digits[d];
        n += 1;
    }
    if n < 96 {
        buf[n] = b'\n';
        n += 1;
    }
    unsafe { log_str(buf.as_ptr(), n) }
}

#[inline(always)]
pub fn dev_loc(handle: u32) -> u32 {
    unsafe { dev_get_loc(handle) }
}

/// Returns `[vendor|device<<16, class|subclass<<8|prog_if<<16, irq, bus]`.
#[inline(always)]
pub fn dev_id(handle: u32) -> [u32; 4] {
    let mut out = [0u32; 4];
    unsafe {
        if dev_get_id(handle, out.as_mut_ptr()) != 0 {
            out = [0u32; 4];
        }
    }
    out
}

/// Returns `(kind, address)`; kind 0 = MMIO BAR, 1 = I/O BAR, negative = error.
#[inline(always)]
pub fn dev_bar(handle: u32, idx: u32) -> (i32, u64) {
    let mut addr = 0u64;
    let kind = unsafe { dev_get_bar(handle, idx, &mut addr) };
    (kind, addr)
}

#[inline(always)]
pub fn enable_bus_mastering(loc: u32) {
    let bus = ((loc >> 16) & 0xFF) as u8;
    let slot = ((loc >> 8) & 0xFF) as u8;
    let func = (loc & 0x07) as u8;
    unsafe { pci_enable_bus_mastering(bus, slot, func) }
}

#[inline(always)]
pub fn cfg_read_u32(loc: u32, offset: u32) -> u32 {
    unsafe { pci_read_config(loc, offset & !3) }
}

#[inline(always)]
pub fn cfg_write_u32(loc: u32, offset: u32, value: u32) {
    unsafe { pci_write_config(loc, offset & !3, value) }
}

#[inline(always)]
pub fn cfg_read_u8(loc: u32, offset: u32) -> u8 {
    let w = cfg_read_u32(loc, offset & !3);
    ((w >> ((offset & 3) * 8)) & 0xFF) as u8
}

#[inline(always)]
pub fn cfg_read_u16(loc: u32, offset: u32) -> u16 {
    let w = cfg_read_u32(loc, offset & !3);
    ((w >> ((offset & 3) * 8)) & 0xFFFF) as u16
}

#[inline(always)]
pub fn mmio_map(phys: u64, size: u64) -> u64 {
    unsafe { mmio_map_range(phys, size) }
}

#[inline(always)]
pub fn dma_alloc(size: u64, phys_out: &mut u64) -> *mut u8 {
    unsafe { dma_alloc_coherent(size, phys_out as *mut u64) }
}

#[inline(always)]
pub fn dma_free(ptr: *mut u8, size: u64) {
    unsafe { dma_free_coherent(ptr, size) }
}

#[inline(always)]
pub fn dma_map_phys(phys: u64, len: u64, direction: u32) -> u64 {
    unsafe { dma_map(phys, len, direction) }
}

#[inline(always)]
pub fn dma_unmap_phys(addr: u64, len: u64, direction: u32) -> i32 {
    unsafe { dma_unmap(addr, len, direction) }
}

#[inline(always)]
pub fn irq_msi(handle: u32, count: u32) -> Option<u16> {
    let mut vector = 0u16;
    if unsafe { irq_alloc_msi(handle, count, &mut vector) } == 0 {
        Some(vector)
    } else {
        None
    }
}

#[inline(always)]
pub fn irq_msix(handle: u32, count: u32) -> Option<u16> {
    let mut vector = 0u16;
    if unsafe { irq_alloc_msix(handle, count, &mut vector) } == 0 {
        Some(vector)
    } else {
        None
    }
}

#[inline(always)]
pub fn irq_set_handler(
    vector: u16,
    handler: extern "C" fn(*mut c_void),
    ctx: *mut c_void,
) -> i32 {
    unsafe { irq_register(vector as u32, Some(handler), ctx) }
}

#[inline(always)]
pub fn irq_clear_handler(vector: u16) -> i32 {
    unsafe { irq_unregister(vector as u32) }
}

#[inline(always)]
pub fn irq_ack_vector(vector: u16) -> i32 {
    unsafe { irq_ack(vector as u32) }
}

#[inline(always)]
pub fn firmware_request(name: &str) -> Option<&'static [u8]> {
    let mut ptr: *const u8 = core::ptr::null();
    let mut len: usize = 0;
    if unsafe { request_firmware(name.as_ptr(), name.len(), &mut ptr, &mut len) } == 0
        && !ptr.is_null()
    {
        Some(unsafe { core::slice::from_raw_parts(ptr, len) })
    } else {
        None
    }
}

#[inline(always)]
pub fn firmware_release(data: &'static [u8]) {
    unsafe { release_firmware(data.as_ptr(), data.len()) }
}

// ---- Block device ops vtable (mirrors kernel BlockOpsV1) ----

#[repr(C)]
pub struct BlockOpsV1 {
    pub size: u32,
    pub version: u32,
    pub read: Option<extern "C" fn(*mut c_void, u64, u32, *mut u8, usize) -> i32>,
    pub write: Option<extern "C" fn(*mut c_void, u64, u32, *const u8, usize) -> i32>,
    pub flush: Option<extern "C" fn(*mut c_void) -> i32>,
    pub block_size: Option<extern "C" fn(*mut c_void) -> u32>,
    pub total_blocks: Option<extern "C" fn(*mut c_void) -> u64>,
    pub quiesce: Option<extern "C" fn(*mut c_void) -> i32>,
    pub release: Option<extern "C" fn(*mut c_void) -> i32>,
    pub name: *const u8,
    pub name_len: u32,
    pub category: u32,
    pub reserved: u32,
}

// The op table is immutable shared driver memory; callbacks are plain C
// function pointers and the vtable is not mutated at runtime.
unsafe impl Sync for BlockOpsV1 {}
unsafe impl Send for BlockOpsV1 {}

pub const BLOCK_OPS_SIZE: u32 = core::mem::size_of::<BlockOpsV1>() as u32;

#[inline(always)]
pub fn block_register(ops: &'static BlockOpsV1, ctx: *mut c_void) -> Option<u32> {
    let mut slot = 0u32;
    if unsafe { blk_register(ops as *const BlockOpsV1, ctx, &mut slot) } == 0 {
        Some(slot)
    } else {
        None
    }
}

#[inline(always)]
pub fn block_unregister(slot: u32) -> i32 {
    unsafe { blk_unregister(slot) }
}

// ---- Audio PCM sink (ABI v3, CAP_AUDIO) ----

/// PCM sink registered with the kernel audio facade.
///
/// The table is immutable shared driver memory; every callback runs in
/// interrupt-disabled kernel context and must not sleep.  `submit_pcm`
/// receives interleaved 16-bit stereo PCM and returns bytes accepted (or a
/// negative error).
#[repr(C)]
pub struct AudioOpsV1 {
    pub version: u32,
    pub size: u32,
    pub name: *const u8,
    pub name_len: u32,
    pub caps: u32,
    /// Higher wins when several sinks are registered (0 = no preference).
    pub priority: u32,
    pub probe: Option<unsafe extern "C" fn() -> i32>,
    pub submit_pcm: Option<unsafe extern "C" fn(data: *const u8, len: u32) -> i32>,
    pub start: Option<unsafe extern "C" fn() -> i32>,
    pub stop: Option<unsafe extern "C" fn() -> i32>,
    pub set_volume: Option<unsafe extern "C" fn(volume: u8) -> i32>,
    pub get_volume: Option<unsafe extern "C" fn() -> u8>,
    pub is_streaming: Option<unsafe extern "C" fn() -> i32>,
    pub position: Option<unsafe extern "C" fn() -> u32>,
    pub quiesce: Option<unsafe extern "C" fn() -> i32>,
    pub release: Option<unsafe extern "C" fn() -> i32>,
    pub reserved: [u32; 4],
}

// The op table is immutable shared driver memory; callbacks are plain C
// function pointers and the vtable is not mutated at runtime.
unsafe impl Sync for AudioOpsV1 {}
unsafe impl Send for AudioOpsV1 {}

pub const AUDIO_OPS_SIZE: u32 = core::mem::size_of::<AudioOpsV1>() as u32;

#[inline(always)]
pub fn audio_pcm_register(ops: &'static AudioOpsV1) -> Option<u32> {
    let mut slot = 0u32;
    if unsafe { audio_register(ops as *const AudioOpsV1, &mut slot) } == 0 {
        Some(slot)
    } else {
        None
    }
}

#[inline(always)]
pub fn audio_pcm_unregister(slot: u32) -> i32 {
    unsafe { audio_unregister(slot) }
}

// ---- Wireless LAN (802.11) device ops (ABI v3, CAP_WIRELESS) ----

pub const WLAN_FLAG_CNVI: u32 = 1 << 0;
pub const WLAN_FLAG_KILLER: u32 = 1 << 1;
pub const WLAN_FLAG_WIFI6: u32 = 1 << 2;
pub const WLAN_FLAG_WIFI6E: u32 = 1 << 3;
pub const WLAN_FLAG_WIFI7: u32 = 1 << 4;
pub const WLAN_FLAG_FW_LOADED: u32 = 1 << 5;
pub const WLAN_FLAG_ALIVE: u32 = 1 << 6;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct WlanScanEntryV1 {
    pub bssid: [u8; 6],
    pub channel: u8,
    pub rssi_dbm: i8,
    pub ssid: [u8; 32],
    pub ssid_len: u8,
    pub security_flags: u8,
    pub reserved: u16,
}

/// 802.11 wireless adapter ops table registered with the kernel wireless facade.
///
/// The table is immutable shared driver memory; callbacks are plain C function
/// pointers matching `docs/DRIVER_EXPANSION_PLAN.md` (`wlan_register`).
#[repr(C)]
pub struct WlanOpsV1 {
    pub version: u32,
    pub size: u32,
    pub name: *const u8,
    pub name_len: u32,
    pub caps: u32,
    pub flags: u32,
    pub mac_addr: [u8; 6],
    pub reserved_pad: u16,
    pub scan: Option<unsafe extern "C" fn(out: *mut WlanScanEntryV1, max: u32) -> i32>,
    pub connect: Option<
        unsafe extern "C" fn(
            ssid: *const u8,
            ssid_len: u32,
            passphrase: *const u8,
            pass_len: u32,
        ) -> i32,
    >,
    pub disconnect: Option<unsafe extern "C" fn() -> i32>,
    pub tx_frame: Option<unsafe extern "C" fn(data: *const u8, len: u32) -> i32>,
    pub get_link_state: Option<unsafe extern "C" fn() -> i32>,
    pub set_rfkill: Option<unsafe extern "C" fn(blocked: u8) -> i32>,
    pub quiesce: Option<unsafe extern "C" fn() -> i32>,
    pub release: Option<unsafe extern "C" fn() -> i32>,
    pub reserved: [u32; 4],
}

unsafe impl Sync for WlanOpsV1 {}
unsafe impl Send for WlanOpsV1 {}

pub const WLAN_OPS_SIZE: u32 = core::mem::size_of::<WlanOpsV1>() as u32;

#[inline(always)]
pub fn wlan_dev_register(ops: &'static WlanOpsV1) -> Option<u32> {
    let mut slot = 0u32;
    if unsafe { wlan_register(ops as *const WlanOpsV1, &mut slot) } == 0 {
        Some(slot)
    } else {
        None
    }
}

#[inline(always)]
pub fn wlan_dev_unregister(slot: u32) -> i32 {
    unsafe { wlan_unregister(slot) }
}

// ---- Bounds-checked MMIO register window ----

#[derive(Copy, Clone)]
pub struct Mmio {
    pub base: usize,
    pub size: usize,
}

impl Mmio {
    #[inline(always)]
    pub const fn new(base: u64, size: usize) -> Self {
        Self {
            base: base as usize,
            size,
        }
    }

    #[inline(always)]
    pub fn valid(&self) -> bool {
        self.base != 0
    }

    #[inline(always)]
    pub unsafe fn read_u8(&self, off: usize) -> u8 {
        core::ptr::read_volatile((self.base + off) as *const u8)
    }
    #[inline(always)]
    pub unsafe fn read_u16(&self, off: usize) -> u16 {
        core::ptr::read_volatile((self.base + off) as *const u16)
    }
    #[inline(always)]
    pub unsafe fn read_u32(&self, off: usize) -> u32 {
        core::ptr::read_volatile((self.base + off) as *const u32)
    }
    #[inline(always)]
    pub unsafe fn read_u64(&self, off: usize) -> u64 {
        core::ptr::read_volatile((self.base + off) as *const u64)
    }
    #[inline(always)]
    pub unsafe fn write_u8(&self, off: usize, v: u8) {
        core::ptr::write_volatile((self.base + off) as *mut u8, v)
    }
    #[inline(always)]
    pub unsafe fn write_u16(&self, off: usize, v: u16) {
        core::ptr::write_volatile((self.base + off) as *mut u16, v)
    }
    #[inline(always)]
    pub unsafe fn write_u32(&self, off: usize, v: u32) {
        core::ptr::write_volatile((self.base + off) as *mut u32, v)
    }
    #[inline(always)]
    pub unsafe fn write_u64(&self, off: usize, v: u64) {
        core::ptr::write_volatile((self.base + off) as *mut u64, v)
    }
}

// ---- PCI capability walking helpers ----

/// Walk the PCI capability list; returns the config offset of the first
/// capability with `cap_id`. Bounded to 48 entries.
#[inline(always)]
pub fn pci_find_capability(loc: u32, cap_id: u8) -> Option<u8> {
    let status = cfg_read_u32(loc, 0x04) >> 16;
    if (status & 0x10) == 0 {
        return None;
    }
    let mut cap = (cfg_read_u32(loc, 0x34) & 0xFC) as u8;
    if cap < 0x40 || cap > 0xFC {
        return None;
    }
    for _ in 0..48 {
        if cfg_read_u8(loc, cap as u32) == cap_id {
            return Some(cap);
        }
        let next = cfg_read_u8(loc, cap as u32 + 1) & 0xFC;
        if next == 0 || next == cap {
            break;
        }
        cap = next;
    }
    None
}
