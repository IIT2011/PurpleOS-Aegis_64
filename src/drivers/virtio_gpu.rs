//! Kernel Virtio-GPU 2D display backend.
//!
//! This is the real transport between the modern Virtio-PCI device and the
//! hardware-independent Aegis3D driver logic: PCI capability mapping, split
//! virtqueue memory, control-queue submission, resource backing and scanout.
//! If the device is absent or any step fails, the caller keeps the existing
//! VBE/software display path.

use ::aegis3d::capability::{feature, Capabilities, DeviceIdentity};
use ::aegis3d::driver::{AccelerationLevel, BackendKind, BackendStatus};
use ::aegis3d::virtio_2d::{ControlQueue, VirtioGpu2d};
use ::aegis3d::virtio_gpu::{
    format, negotiate, parse_pci_capabilities, pci_cfg_type, GpuFeatures, MemEntry, QueueRequest,
    Rect, VirtioMmio, VirtioPciLayout, VirtioPciModern, DESC_F_NEXT, DESC_F_WRITE,
};

use crate::drivers::{dma, pci, serial};
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

const VIRTIO_GPU_VENDOR: u16 = 0x1af4;
const VIRTIO_GPU_DEVICE: u16 = 0x1050;
const QUEUE_SIZE: u16 = 64;
const QUEUE_PAGES_BYTES: usize = 4096;
const CONTROL_BUFFER_BYTES: usize = 4096;
const CONTROL_RESPONSE_OFFSET: u64 = 2048;
const SUBMIT_TIMEOUT_TICKS: u64 = 100;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct DmaPage {
    cpu: u64,
    dma: u64,
}

struct KernelMmio {
    bars: [u64; 6],
}

fn mmio_read8(address: u64) -> u8 {
    // SAFETY: address is inside a BAR mapped PAGE_MMIO by `map_virtio_bars`.
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

fn mmio_read16(address: u64) -> u16 {
    // SAFETY: see `mmio_read8`; 16-bit access is aligned by the Virtio layout.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn mmio_read32(address: u64) -> u32 {
    // SAFETY: see `mmio_read8`; 32-bit access is aligned by the Virtio layout.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn mmio_write8(address: u64, value: u8) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u8, value) }
}

fn mmio_write16(address: u64, value: u16) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn mmio_write32(address: u64, value: u32) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

impl KernelMmio {
    fn address(&self, bar: u8, offset: u64) -> Option<u64> {
        let base = *self.bars.get(bar as usize)?;
        if base == 0 {
            None
        } else {
            base.checked_add(offset)
        }
    }
}

impl VirtioMmio for KernelMmio {
    fn read8(&mut self, bar: u8, offset: u64) -> u8 {
        self.address(bar, offset).map(mmio_read8).unwrap_or(0)
    }

    fn read16(&mut self, bar: u8, offset: u64) -> u16 {
        self.address(bar, offset).map(mmio_read16).unwrap_or(0)
    }

    fn read32(&mut self, bar: u8, offset: u64) -> u32 {
        self.address(bar, offset).map(mmio_read32).unwrap_or(0)
    }

    fn write8(&mut self, bar: u8, offset: u64, value: u8) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write8(address, value);
        }
    }

    fn write16(&mut self, bar: u8, offset: u64, value: u16) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write16(address, value);
        }
    }

    fn write32(&mut self, bar: u8, offset: u64, value: u32) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write32(address, value);
        }
    }
}

fn read_pci_config(device: &pci::PciDevice) -> [u8; 256] {
    let mut config = [0u8; 256];
    let mut offset = 0usize;
    while offset < config.len() {
        let value = pci::read_config_u32(device.bus, device.slot, device.func, offset as u8);
        config[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        offset += 4;
    }
    config
}

fn raw_bar(device: &pci::PciDevice, index: usize) -> u32 {
    match index {
        0 => device.bar0,
        1 => device.bar1,
        2 => device.bar2,
        3 => device.bar3,
        4 => device.bar4,
        5 => device.bar5,
        _ => u32::MAX,
    }
}

fn map_virtio_bars(
    device: &pci::PciDevice,
    layout: VirtioPciLayout,
) -> Result<KernelMmio, &'static str> {
    let mut bars = [0u64; 6];
    for capability in [layout.common, layout.notify, layout.isr, layout.device]
        .into_iter()
        .flatten()
    {
        let index = capability.bar as usize;
        if index >= 6 || raw_bar(device, index) & 1 != 0 {
            return Err("Virtio capability is not in an MMIO BAR");
        }
        let base = device.bar_addr_64(index);
        if base == 0 || capability.length == 0 {
            return Err("Virtio MMIO BAR is unavailable");
        }
        let start = base
            .checked_add(capability.offset as u64)
            .ok_or("Virtio MMIO offset overflow")?;
        let length = capability.length as usize;
        vmm::map_mmio_range(start, length)?;
        bars[index] = base;
    }
    Ok(KernelMmio { bars })
}

fn allocate_dma(bytes: usize) -> Result<DmaPage, &'static str> {
    // SAFETY: the kernel DMA helper returns a zeroed, page-aligned,
    // kernel-owned coherent allocation.
    let (pointer, dma) = unsafe { dma::alloc_coherent(bytes) }.ok_or("DMA allocation failed")?;
    Ok(DmaPage {
        cpu: pointer as u64,
        dma,
    })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if page.cpu != 0 {
        // SAFETY: page was returned by allocate_dma and is freed once after
        // the queue using it is gone.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

fn read_u16(address: u64) -> u16 {
    // SAFETY: queue memory is DMA-visible RAM allocated by this module.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn write_u16(address: u64, value: u16) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn read_u32(address: u64) -> u32 {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

fn write_u64(address: u64, value: u64) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u64, value) }
}

struct KernelControlQueue {
    transport: VirtioPciModern<KernelMmio>,
    desc: DmaPage,
    avail: DmaPage,
    used: DmaPage,
    control: DmaPage,
    size: u16,
    avail_index: u16,
    used_seen: u16,
}

impl KernelControlQueue {
    fn new(
        transport: VirtioPciModern<KernelMmio>,
        desc: DmaPage,
        avail: DmaPage,
        used: DmaPage,
        control: DmaPage,
        size: u16,
    ) -> Self {
        Self {
            transport,
            desc,
            avail,
            used,
            control,
            size,
            avail_index: 0,
            used_seen: 0,
        }
    }
}

impl ControlQueue for KernelControlQueue {
    fn submit_control(
        &mut self,
        request: &[u8],
        response: &mut [u8],
    ) -> Result<usize, ::aegis3d::virtio_2d::VirtioGpuError> {
        use ::aegis3d::virtio_2d::VirtioGpuError;
        if request.is_empty()
            || response.is_empty()
            || request.len() > CONTROL_RESPONSE_OFFSET as usize
            || response.len() > CONTROL_RESPONSE_OFFSET as usize
        {
            return Err(VirtioGpuError::Queue);
        }
        // Copy the request into DMA memory visible to the device.
        // SAFETY: the control page is kernel-owned DMA memory and the bounds
        // were checked above.
        unsafe {
            core::ptr::copy_nonoverlapping(
                request.as_ptr(),
                self.control.cpu as *mut u8,
                request.len(),
            );
        }
        write_u64(self.desc.cpu, self.control.dma);
        write_u32(self.desc.cpu + 8, request.len() as u32);
        write_u16(self.desc.cpu + 12, DESC_F_NEXT);
        write_u16(self.desc.cpu + 14, 1);

        write_u64(
            self.desc.cpu + 16,
            self.control.dma + CONTROL_RESPONSE_OFFSET,
        );
        write_u32(self.desc.cpu + 24, response.len() as u32);
        write_u16(self.desc.cpu + 28, DESC_F_WRITE);
        write_u16(self.desc.cpu + 30, 0);

        let ring_slot = (self.avail_index % self.size) as u64;
        write_u16(self.avail.cpu + 4 + ring_slot * 2, 0);
        self.avail_index = self.avail_index.wrapping_add(1);
        write_u16(self.avail.cpu + 2, self.avail_index);
        fence(Ordering::SeqCst);
        self.transport
            .notify_queue(0)
            .map_err(|_| VirtioGpuError::Queue)?;

        let start = crate::drivers::pit::get_ticks();
        loop {
            let used_index = read_u16(self.used.cpu + 2);
            if used_index != self.used_seen {
                let slot = (self.used_seen % self.size) as u64;
                let id = read_u32(self.used.cpu + 4 + slot * 8);
                let length = read_u32(self.used.cpu + 8 + slot * 8) as usize;
                self.used_seen = used_index;
                if id != 0 {
                    return Err(VirtioGpuError::Queue);
                }
                let copied = length.min(response.len());
                // SAFETY: response DMA area is kernel-owned and at least
                // `response.len()` bytes.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        (self.control.cpu + CONTROL_RESPONSE_OFFSET) as *const u8,
                        response.as_mut_ptr(),
                        copied,
                    );
                }
                return Ok(copied);
            }
            if crate::drivers::pit::get_ticks().saturating_sub(start) > SUBMIT_TIMEOUT_TICKS {
                return Err(VirtioGpuError::Queue);
            }
            core::hint::spin_loop();
        }
    }
}

pub struct VirtioDisplay {
    gpu: VirtioGpu2d<KernelControlQueue>,
    resource: u32,
    backing_cpu: u64,
    backing_dma: u64,
    width: u32,
    height: u32,
    bytes: u64,
}

impl VirtioDisplay {
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities::unverified(DeviceIdentity::virtio(VIRTIO_GPU_DEVICE));
        caps.features = feature::PRESENT_2D
            | feature::SHARED_MEMORY
            | feature::TEXTURE_2D
            | feature::RENDER_TARGET
            | feature::DEPTH_TEST
            | feature::ALPHA_BLEND
            | feature::VERTEX_SHADER
            | feature::FRAGMENT_SHADER
            | feature::TEXTURE_SAMPLING
            | feature::UNIFORM_BUFFER
            | feature::FENCES
            | feature::BUFFER_OBJECTS
            | feature::SOFTWARE_RASTER
            | feature::BLUR_CHAIN
            | feature::SDF_ROUNDED_RECT;
        caps.max_texture_2d = self.width.max(self.height);
        caps.max_render_target = self.width.min(u16::MAX as u32) as u16;
        caps.max_buffer_bytes = self.bytes.max(64 * 1024 * 1024);
        caps.shared_memory_bytes = self.bytes;
        caps.max_queues = 1;
        caps.queue_count = 1;
        caps.shader_model = 1;
        caps
    }

    /// Copy an ARGB8888/XRGB8888 frame into the scanout resource and flush it.
    /// Returns false on a malformed frame or device error.
    pub fn present(&mut self, pixels: &[u32], width: u32, height: u32) -> bool {
        if width != self.width || height != self.height {
            return false;
        }
        let count = match (width as usize).checked_mul(height as usize) {
            Some(value) if value <= pixels.len() => value,
            _ => return false,
        };
        // SAFETY: backing is a kernel-owned DMA allocation of at least
        // width*height*4 bytes and the source length was checked.
        unsafe {
            core::ptr::copy_nonoverlapping(pixels.as_ptr(), self.backing_cpu as *mut u32, count);
        }
        let rect = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        self.gpu.transfer_to_host(self.resource, rect, 0).is_ok()
            && self.gpu.flush(self.resource, rect).is_ok()
    }
}

static VIRTIO_DISPLAY: Spinlock<Option<VirtioDisplay>> = Spinlock::new(None);

pub fn is_ready() -> bool {
    VIRTIO_DISPLAY.lock().is_some()
}

pub fn backend_status() -> Option<BackendStatus> {
    let guard = VIRTIO_DISPLAY.lock();
    guard.as_ref().map(|display| BackendStatus {
        kind: BackendKind::VirtioGpu2d,
        level: AccelerationLevel::Gpu2d,
        initialized: true,
        capabilities: display.capabilities(),
        reason: "Virtio-GPU 2D resource scanout verified",
    })
}

pub fn present(pixels: &[u32], width: u32, height: u32) -> bool {
    VIRTIO_DISPLAY
        .lock()
        .as_mut()
        .is_some_and(|display| display.present(pixels, width, height))
}

fn bring_up(device: &pci::PciDevice) -> Result<VirtioDisplay, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        serial::print("Virtio-GPU: cap chain head=0x");
        serial::print_hex(config[0x34] as u64);
        serial::print(" common=");
        serial::print_hex(layout.common.map(|c| c.offset as u64).unwrap_or(0));
        serial::print(" notify=");
        serial::print_hex(layout.notify.map(|c| c.offset as u64).unwrap_or(0));
        serial::print(" isr=");
        serial::print_hex(layout.isr.map(|c| c.offset as u64).unwrap_or(0));
        serial::print(" device=");
        serial::print_hex(layout.device.map(|c| c.offset as u64).unwrap_or(0));
        serial::println("");
        let mut pointer = config[0x34] as usize;
        let mut visited = [false; 256];
        for _ in 0..12 {
            if pointer == 0 || pointer + 2 >= config.len() || visited[pointer] {
                break;
            }
            visited[pointer] = true;
            serial::print("  cap 0x");
            serial::print_hex(pointer as u64);
            serial::print(" id=0x");
            serial::print_hex(config[pointer] as u64);
            serial::print(" next=0x");
            serial::print_hex(config[pointer + 1] as u64);
            serial::println("");
            let next = config[pointer + 1] as usize;
            if next == 0 {
                break;
            }
            pointer = next;
        }
        return Err("Virtio modern PCI capabilities incomplete");
    }
    let mmio = map_virtio_bars(device, layout)?;
    let mut transport =
        VirtioPciModern::new(mmio, layout).map_err(|_| "Virtio transport rejected")?;

    let desc = allocate_dma(QUEUE_PAGES_BYTES)?;
    let avail = match allocate_dma(QUEUE_PAGES_BYTES) {
        Ok(page) => page,
        Err(error) => {
            free_dma(desc, QUEUE_PAGES_BYTES);
            return Err(error);
        }
    };
    let used = match allocate_dma(QUEUE_PAGES_BYTES) {
        Ok(page) => page,
        Err(error) => {
            free_dma(desc, QUEUE_PAGES_BYTES);
            free_dma(avail, QUEUE_PAGES_BYTES);
            return Err(error);
        }
    };
    let control = match allocate_dma(CONTROL_BUFFER_BYTES) {
        Ok(page) => page,
        Err(error) => {
            free_dma(desc, QUEUE_PAGES_BYTES);
            free_dma(avail, QUEUE_PAGES_BYTES);
            free_dma(used, QUEUE_PAGES_BYTES);
            return Err(error);
        }
    };

    let queue = QueueRequest {
        index: 0,
        size: QUEUE_SIZE,
        desc_addr: desc.dma,
        avail_addr: avail.dma,
        used_addr: used.dma,
    };
    let features = match transport.initialize(0, &[queue], 100_000) {
        Ok(features) => features,
        Err(_) => {
            free_dma(desc, QUEUE_PAGES_BYTES);
            free_dma(avail, QUEUE_PAGES_BYTES);
            free_dma(used, QUEUE_PAGES_BYTES);
            free_dma(control, CONTROL_BUFFER_BYTES);
            return Err("Virtio feature negotiation or queue setup failed");
        }
    };
    let queue = KernelControlQueue::new(transport, desc, avail, used, control, QUEUE_SIZE);
    let mut gpu = VirtioGpu2d::new(queue, features);

    let display = gpu
        .probe_display()
        .map_err(|_| "Virtio-GPU display information unavailable")?;
    let mode = display
        .modes
        .iter()
        .find(|mode| mode.enabled != 0 && mode.r.width != 0 && mode.r.height != 0)
        .copied()
        .ok_or("Virtio-GPU has no enabled scanout mode")?;
    let width = mode.r.width;
    let height = mode.r.height;
    let bytes = (width as u64)
        .checked_mul(height as u64)
        .and_then(|value| value.checked_mul(4))
        .ok_or("Virtio-GPU scanout size overflow")?;
    if bytes == 0 || bytes > u32::MAX as u64 {
        return Err("Virtio-GPU scanout size unsupported");
    }

    let resource = gpu
        .create_resource(width, height, format::B8G8R8A8_UNORM)
        .map_err(|_| "Virtio-GPU resource creation failed")?;
    let backing = allocate_dma(bytes as usize)?;
    // Paint an unmistakable test pattern: violet field, white border and
    // three color bars. The compositor can replace this through `present`.
    // SAFETY: backing is at least width*height*4 bytes.
    unsafe {
        let pixels =
            core::slice::from_raw_parts_mut(backing.cpu as *mut u32, (width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let border = x < 4 || y < 4 || x + 4 >= width || y + 4 >= height;
                let color = if border {
                    0xFFFF_FFFF
                } else if y < height / 3 {
                    0xFF2A_1048
                } else if y < (2 * height) / 3 {
                    0xFF7B_2FBF
                } else {
                    0xFFC0_84FC
                };
                pixels[(y * width + x) as usize] = color;
            }
        }
    }
    let entry = MemEntry {
        addr: backing.dma,
        length: bytes as u32,
        padding: 0,
    };
    gpu.attach_backing(resource, &[entry])
        .map_err(|_| "Virtio-GPU backing attachment failed")?;
    let rect = Rect {
        x: 0,
        y: 0,
        width,
        height,
    };
    gpu.set_scanout(0, resource, rect)
        .map_err(|_| "Virtio-GPU scanout setup failed")?;
    gpu.transfer_to_host(resource, rect, 0)
        .map_err(|_| "Virtio-GPU resource transfer failed")?;
    gpu.flush(resource, rect)
        .map_err(|_| "Virtio-GPU resource flush failed")?;

    Ok(VirtioDisplay {
        gpu,
        resource,
        backing_cpu: backing.cpu,
        backing_dma: backing.dma,
        width,
        height,
        bytes,
    })
}

pub fn init() -> bool {
    if is_ready() {
        return true;
    }
    let Some(device) = pci::find_device(VIRTIO_GPU_VENDOR, VIRTIO_GPU_DEVICE) else {
        return false;
    };
    match bring_up(&device) {
        Ok(display) => {
            serial::print("Virtio-GPU: 2D scanout online ");
            serial::print_u64(display.width as u64);
            serial::print("x");
            serial::print_u64(display.height as u64);
            serial::print(", resource backing DMA 0x");
            serial::print_hex(display.backing_dma);
            serial::println("");
            *VIRTIO_DISPLAY.lock() = Some(display);
            true
        }
        Err(reason) => {
            serial::print("Virtio-GPU: unavailable: ");
            serial::println(reason);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dma_pages_are_zeroed_and_page_aligned() {
        let page = allocate_dma(4096).unwrap();
        assert_eq!(page.cpu % 4096, 0);
        assert_eq!(page.dma % 4096, 0);
        assert_eq!(read_u32(page.cpu), 0);
        write_u32(page.cpu, 0xdead_beef);
        assert_eq!(read_u32(page.cpu), 0xdead_beef);
        free_dma(page, 4096);
    }

    #[test]
    fn virtio_layout_without_device_capability_is_rejected() {
        let layout = VirtioPciLayout::default();
        assert!(!layout.complete());
    }

    #[test]
    fn feature_negotiation_keeps_2d_separate_from_virgl() {
        let device = (1u64 << 32) | 1;
        let negotiated = negotiate(device, 0, true).unwrap();
        assert_eq!(negotiated, GpuFeatures(1u64 << 32));
        assert!(!negotiated.supports_3d());
    }
}
