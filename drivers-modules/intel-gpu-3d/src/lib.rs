//! Intel Gen12 (Xe-LP / Alder Lake-P) 3D Pipeline driver (`intel-gpu-3d`) —
//! Aegis64 APDRV module (ABI v2).
//!
//! Probes Intel Gen12 integrated GPUs via the stable APDRV ABI v2 import
//! surface (`pci_find_bar0`, `pci_enable_bus_mastering`, `mmio_map_range`,
//! `dma_alloc_coherent`, `dma_free_coherent`, `log_str`) and allocates the
//! coherent Gen12 state heap for EU shader ISA + Display Pipe A surface flips.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicBool, Ordering};

extern "C" {
    fn pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64;
    fn pci_enable_bus_mastering(bus: u8, slot: u8, func: u8);
    fn mmio_map_range(phys: u64, size: u64) -> u64;
    fn dma_alloc_coherent(size: u64, phys_out: *mut u64) -> *mut u8;
    fn dma_free_coherent(ptr: *mut u8, size: u64);
    fn log_str(ptr: *const u8, len: usize);
}

fn log(msg: &str) {
    unsafe { log_str(msg.as_ptr(), msg.len()) }
}

const VENDOR_INTEL: u16 = 0x8086;
const SUPPORTED_GEN12: &[u16] = &[
    0x46A6, // Alder Lake-P GT2 (Iris Xe)
    0x46A8, // Alder Lake-P GT2
    0x4626, // Alder Lake-P GT1
    0x9A49, // Tiger Lake-LP GT2
];

const MMIO_SIZE: u64 = 2 * 1024 * 1024; // 2 MiB GTTMMADR register window
const STATE_HEAP_BYTES: u64 = 16 * 1024;
const REG_PLANE_SURF_1_A: usize = 0x7019C;

struct Gen12Dev {
    mmio: usize,
    device_id: u16,
    state_heap_virt: *mut u8,
    state_heap_phys: u64,
    ready: bool,
}

impl Gen12Dev {
    const fn new() -> Self {
        Self {
            mmio: 0,
            device_id: 0,
            state_heap_virt: core::ptr::null_mut(),
            state_heap_phys: 0,
            ready: false,
        }
    }

    unsafe fn release_dma(&mut self) {
        if !self.state_heap_virt.is_null() {
            dma_free_coherent(self.state_heap_virt, STATE_HEAP_BYTES);
            self.state_heap_virt = core::ptr::null_mut();
            self.state_heap_phys = 0;
        }
    }

    fn init_hw(&mut self, mmio: usize, dev_id: u16) -> Result<(), ()> {
        self.mmio = mmio;
        self.device_id = dev_id;
        let mut phys = 0u64;
        let virt = unsafe { dma_alloc_coherent(STATE_HEAP_BYTES, &mut phys) };
        if virt.is_null() {
            return Err(());
        }
        unsafe { core::ptr::write_bytes(virt, 0, STATE_HEAP_BYTES as usize) };
        self.state_heap_virt = virt;
        self.state_heap_phys = phys;
        self.ready = true;
        Ok(())
    }

    unsafe fn flip_pipe_a_surface(&self, ggtt_addr: u32) {
        if self.ready && self.mmio != 0 {
            core::ptr::write_volatile(
                (self.mmio + REG_PLANE_SURF_1_A) as *mut u32,
                ggtt_addr & !0xFFF,
            );
        }
    }
}

static mut DEV: Gen12Dev = Gen12Dev::new();
static LOCK: AtomicBool = AtomicBool::new(false);

fn lock_dev() -> *mut Gen12Dev {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    unsafe { &mut *core::ptr::addr_of_mut!(DEV) }
}

fn unlock_dev() {
    LOCK.store(false, Ordering::Release);
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    0
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let dev = lock_dev();
    let d = unsafe { &mut *dev };
    unsafe { d.release_dma() };
    d.ready = false;
    unlock_dev();
    0
}

#[no_mangle]
pub extern "C" fn driver_probe(vendor: u32, device: u32) -> i32 {
    if vendor != VENDOR_INTEL as u32 || !SUPPORTED_GEN12.contains(&(device as u16)) {
        return -1;
    }
    let mut loc: u32 = 0;
    let bar0 = unsafe { pci_find_bar0(vendor as u16, device as u16, &mut loc) };
    if bar0 == 0 || (bar0 & 1) != 0 {
        log("intel-gpu-3d probe: GTTMMADR BAR0 not found\n");
        return -1;
    }
    let (bus, slot, func) = ((loc >> 16) as u8, (loc >> 8) as u8, loc as u8);
    unsafe { pci_enable_bus_mastering(bus, slot, func) };
    let mmio = unsafe { mmio_map_range(bar0 & !0xF, MMIO_SIZE) };
    if mmio == 0 {
        log("intel-gpu-3d probe: GTTMMADR map failed\n");
        return -1;
    }
    let dev = lock_dev();
    let rc = unsafe { &mut *dev }.init_hw(mmio as usize, device as u16);
    unlock_dev();
    if rc.is_ok() {
        log("intel-gpu-3d module: Gen12 Xe-LP state heap ready\n");
        0
    } else {
        log("intel-gpu-3d probe: state heap allocation failed\n");
        -1
    }
}

#[no_mangle]
pub extern "C" fn gpu_ready() -> i32 {
    let dev = lock_dev();
    let ready = unsafe { &*dev }.ready;
    unlock_dev();
    ready as i32
}

#[no_mangle]
pub extern "C" fn gpu_device_id() -> u32 {
    let dev = lock_dev();
    let id = unsafe { &*dev }.device_id as u32;
    unlock_dev();
    id
}

#[no_mangle]
pub extern "C" fn gpu_flip_pipe_a(ggtt_addr: u32) -> i32 {
    let dev = lock_dev();
    let d = unsafe { &*dev };
    if !d.ready {
        unlock_dev();
        return -1;
    }
    unsafe { d.flip_pipe_a_surface(ggtt_addr) };
    unlock_dev();
    0
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        #[cfg(target_arch = "x86_64")]
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
        #[cfg(not(target_arch = "x86_64"))]
        core::hint::spin_loop();
    }
}
