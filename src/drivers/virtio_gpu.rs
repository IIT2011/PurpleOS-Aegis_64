//! Kernel Virtio-GPU display backend.
//!
//! This is the real transport between the modern Virtio-PCI device and the
//! hardware-independent Aegis3D driver logic: PCI capability mapping, split
//! virtqueue memory, control-queue submission, resource backing and scanout.
//! When the device offers `VIRTIO_GPU_F_VIRGL`, the driver also creates a 3D
//! context, renders a verified clear into a 3D scanout resource and only then
//! reports hardware 3D.  If the device is absent or any step fails, the caller
//! keeps the existing VBE/software display path.

use ::aegis3d::capability::{feature, Capabilities, DeviceIdentity};
use ::aegis3d::driver::{AccelerationLevel, BackendKind, BackendStatus};
use ::aegis3d::virgl::{self, CommandStream, HandleAllocator};
use ::aegis3d::virtio_2d::ControlQueue;
use ::aegis3d::virtio_3d::{
    bgra8_bytes, choose_capset, Capset, VirtioGpu3d, BIND_RENDER_TARGET_SCANOUT,
};
use ::aegis3d::virtio_gpu::{
    format, parse_pci_capabilities, Box3d, MemEntry, QueueRequest, Rect, VirtioMmio, VirtioPciLayout,
    VirtioPciModern, CONTROL_QUEUE, DESC_F_NEXT, DESC_F_WRITE, VIRTIO_GPU_F_CONTEXT_INIT,
    VIRTIO_GPU_F_VIRGL,
};

use crate::drivers::{dma, pci, serial};
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

const VIRTIO_GPU_VENDOR: u16 = 0x1af4;
const VIRTIO_GPU_DEVICE: u16 = 0x1050;
const QUEUE_SIZE: u16 = 64;
const QUEUE_PAGES_BYTES: usize = 4096;
/// Control requests (including Virgl command streams) and responses share one
/// DMA page split at the response offset.
const CONTROL_BUFFER_BYTES: usize = 128 * 1024;
const CONTROL_RESPONSE_OFFSET: u64 = 64 * 1024;
/// Bring-up runs with interrupts disabled, so the submission timeout must not
/// depend on the IRQ-driven PIT tick counter.  Bound it with the TSC instead;
/// at ~2-3 GHz this is roughly one second.
const SUBMIT_TIMEOUT_CYCLES: u64 = 2_000_000_000;

#[inline]
fn timestamp() -> u64 {
    // SAFETY: RDTSC is available on every x86_64 CPU this kernel targets.
    unsafe { core::arch::x86_64::_rdtsc() }
}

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

/// Clear PCI bus-master enable after a failed bring-up.  Only the command
/// word is written (status is written as zero) so error status bits are not
/// accidentally cleared.
fn disable_bus_mastering(device: &pci::PciDevice) {
    let command = pci::read_config_u32(device.bus, device.slot, device.func, 0x04) as u16;
    pci::write_config_u32(
        device.bus,
        device.slot,
        device.func,
        0x04,
        u32::from(command & !0x0004),
    );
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

/// Frees a DMA allocation on every error path unless explicitly disarmed.
struct BackingDma {
    page: DmaPage,
    bytes: usize,
    armed: bool,
}

impl BackingDma {
    fn new(page: DmaPage, bytes: usize) -> Self {
        Self {
            page,
            bytes,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for BackingDma {
    fn drop(&mut self) {
        if self.armed {
            free_dma(self.page, self.bytes);
        }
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

fn read_u32_from(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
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

impl Drop for KernelControlQueue {
    fn drop(&mut self) {
        // Stop the device before returning queue memory to the allocator: a
        // device that still owns the queue could DMA into freed pages.
        let _ = self.transport.reset(100_000);
        free_dma(self.desc, QUEUE_PAGES_BYTES);
        free_dma(self.avail, QUEUE_PAGES_BYTES);
        free_dma(self.used, QUEUE_PAGES_BYTES);
        free_dma(self.control, CONTROL_BUFFER_BYTES);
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
            .notify_queue(CONTROL_QUEUE)
            .map_err(|_| VirtioGpuError::Queue)?;

        let start = timestamp();
        loop {
            let used_index = read_u16(self.used.cpu + 2);
            if used_index != self.used_seen {
                // The device wrote the used entry before publishing the
                // index; order our reads after observing it.
                fence(Ordering::SeqCst);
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
            if timestamp().wrapping_sub(start) > SUBMIT_TIMEOUT_CYCLES {
                return Err(VirtioGpuError::Queue);
            }
            core::hint::spin_loop();
        }
    }
}

/// Verified Virgl state: a context and the 3D resource that is scanned out.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct VirglState {
    context: u32,
    capset_id: u32,
}

pub struct VirtioDisplay {
    gpu: VirtioGpu3d<KernelControlQueue>,
    resource: u32,
    backing_cpu: u64,
    backing_dma: u64,
    width: u32,
    height: u32,
    native_width: u32,
    native_height: u32,
    bytes: u64,
    virgl: Option<VirglState>,
}

impl VirtioDisplay {
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.native_width, self.native_height)
    }

    pub fn capabilities(&self) -> Capabilities {
        if self.virgl.is_some() {
            return self.gpu.capabilities();
        }
        // 2D-only mode: only claim what the verified resource scanout path
        // actually provides.  Shader, render-target, blending and other 3D
        // features are software-rasterizer features, not device features.
        let mut caps = Capabilities::unverified(DeviceIdentity::virtio(VIRTIO_GPU_DEVICE));
        caps.features = feature::PRESENT_2D
            | feature::SHARED_MEMORY
            | feature::TEXTURE_2D
            | feature::FENCES
            | feature::SOFTWARE_RASTER
            | feature::BLUR_CHAIN
            | feature::SDF_ROUNDED_RECT;
        caps.max_texture_2d = self.width.max(self.height);
        caps.max_render_target = 0;
        caps.max_buffer_bytes = self.bytes;
        caps.shared_memory_bytes = self.bytes;
        caps.max_queues = 1;
        caps.queue_count = 1;
        caps.shader_model = 0;
        caps
    }

    /// Copy an ARGB8888/XRGB8888 frame into the scanout resource and flush it.
    /// Returns false on a malformed frame or device error.
    pub fn present(&mut self, pixels: &[u32], width: u32, height: u32) -> bool {
        let full = [crate::compositor::surface::Rect::new(0, 0, width as usize, height as usize)];
        self.present_regions(pixels, width, height, &full)
    }

    /// Reallocate the 2D scanout resource and DMA backing when the compositor
    /// uses a different resolution than the device's initial boot scanout
    /// (for example QEMU GTK reporting 640x480 while the linear framebuffer
    /// runs at 1280x800).
    fn resize_scanout(&mut self, width: u32, height: u32) -> bool {
        let Some(new_bytes) = bgra8_bytes(width, height) else {
            return false;
        };
        if new_bytes == 0 || new_bytes > u32::MAX as u64 {
            return false;
        }
        let new_backing = match allocate_dma(new_bytes as usize) {
            Ok(page) => page,
            Err(_) => {
                serial::println("Virtio-GPU: resize DMA allocation failed");
                return false;
            }
        };
        let mut backing_guard = BackingDma::new(new_backing, new_bytes as usize);
        let new_resource = match self
            .gpu
            .base_mut()
            .create_resource(width, height, format::B8G8R8A8_UNORM)
        {
            Ok(id) => id,
            Err(_) => {
                serial::println("Virtio-GPU: resize create_resource failed");
                return false;
            }
        };
        let entry = MemEntry {
            addr: new_backing.dma,
            length: new_bytes as u32,
            padding: 0,
        };
        if self
            .gpu
            .base_mut()
            .attach_backing(new_resource, &[entry])
            .is_err()
        {
            let _ = self.gpu.base_mut().destroy_resource(new_resource);
            serial::println("Virtio-GPU: resize attach_backing failed");
            return false;
        }
        let full_rect = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        if self
            .gpu
            .base_mut()
            .set_scanout(0, new_resource, full_rect)
            .is_err()
        {
            let _ = self.gpu.base_mut().destroy_resource(new_resource);
            serial::println("Virtio-GPU: resize set_scanout failed");
            return false;
        }
        let old_resource = self.resource;
        let old_backing = DmaPage {
            cpu: self.backing_cpu,
            dma: self.backing_dma,
        };
        let old_bytes = self.bytes as usize;
        backing_guard.disarm();
        self.resource = new_resource;
        self.backing_cpu = new_backing.cpu;
        self.backing_dma = new_backing.dma;
        self.width = width;
        self.height = height;
        self.bytes = new_bytes;
        if self.gpu.base_mut().destroy_resource(old_resource).is_ok() {
            free_dma(old_backing, old_bytes);
        } else {
            serial::println("Virtio-GPU: old scanout backing kept reserved (destroy failed)");
        }
        serial::print("Virtio-GPU: resized scanout to ");
        serial::print_u64(width as u64);
        serial::print("x");
        serial::print_u64(height as u64);
        serial::println("");
        true
    }

    /// Copy only the damaged row spans into the scanout resource and flush them.
    pub fn present_regions(
        &mut self,
        pixels: &[u32],
        width: u32,
        height: u32,
        regions: &[crate::compositor::surface::Rect],
    ) -> bool {
        let mut resized = false;
        if width != self.width || height != self.height {
            if !self.resize_scanout(width, height) {
                return false;
            }
            resized = true;
        }
        let count = match (width as usize).checked_mul(height as usize) {
            Some(value) if value <= pixels.len() => value,
            _ => return false,
        };
        let screen = crate::compositor::surface::Rect::new(0, 0, width as usize, height as usize);
        let mut min_y = usize::MAX;
        let mut max_y = 0usize;
        let mut min_x = usize::MAX;
        let mut max_x = 0usize;
        if resized {
            min_x = 0;
            min_y = 0;
            max_x = width as usize;
            max_y = height as usize;
        } else {
            for region in regions {
                if let Some(clamped) = region.intersection(&screen) {
                    min_x = min_x.min(clamped.x as usize);
                    min_y = min_y.min(clamped.y as usize);
                    max_x = max_x.max(clamped.right() as usize);
                    max_y = max_y.max(clamped.bottom() as usize);
                }
            }
        }
        if min_y >= max_y || min_x >= max_x {
            return true;
        }
        // Copy only the dirty rows into the DMA backing buffer, then transfer
        // and flush that row-aligned span so byte `offset` stays exact.
        let row_pixels = width as usize;
        let dst_all = unsafe { core::slice::from_raw_parts_mut(self.backing_cpu as *mut u32, count) };
        for y in min_y..max_y {
            let start = y * row_pixels + min_x;
            let end = y * row_pixels + max_x;
            dst_all[start..end].copy_from_slice(&pixels[start..end]);
        }
        let dirty_rect = Rect {
            x: 0,
            y: min_y as u32,
            width,
            height: (max_y - min_y) as u32,
        };
        let offset = (min_y as u64) * (row_pixels as u64) * 4;
        if let Err(err) = self.gpu.base_mut().transfer_to_host(self.resource, dirty_rect, offset) {
            serial::print("Virtio-GPU: transfer_to_host failed: ");
            serial::println(match err {
                ::aegis3d::virtio_2d::VirtioGpuError::InvalidRect => "InvalidRect",
                ::aegis3d::virtio_2d::VirtioGpuError::InvalidBacking => "InvalidBacking",
                ::aegis3d::virtio_2d::VirtioGpuError::NotAttached => "NotAttached",
                ::aegis3d::virtio_2d::VirtioGpuError::DeviceError(_) => "DeviceError",
                _ => "other",
            });
            return false;
        }
        if let Err(err) = self.gpu.base_mut().flush(self.resource, dirty_rect) {
            serial::print("Virtio-GPU: flush failed: ");
            serial::println(match err {
                ::aegis3d::virtio_2d::VirtioGpuError::InvalidRect => "InvalidRect",
                ::aegis3d::virtio_2d::VirtioGpuError::InvalidBacking => "InvalidBacking",
                ::aegis3d::virtio_2d::VirtioGpuError::NotAttached => "NotAttached",
                ::aegis3d::virtio_2d::VirtioGpuError::DeviceError(_) => "DeviceError",
                _ => "other",
            });
            return false;
        }
        true
    }
    /// Present rows `dirty_y..height` from a linear ARGB8888/XRGB8888 framebuffer
    /// (such as the GOP framebuffer holding the firmware logo and boot splash).
    pub fn present_linear_fb(
        &mut self,
        fb: *const u32,
        width: usize,
        height: usize,
        pitch: usize,
        mut dirty_y: usize,
    ) -> bool {
        if fb.is_null() || width == 0 || height == 0 || pitch < width {
            return false;
        }
        let w = width as u32;
        let h = height as u32;
        if w != self.width || h != self.height {
            if !self.resize_scanout(w, h) {
                return false;
            }
            dirty_y = 0;
        }
        if dirty_y >= height {
            return true;
        }
        let Some(count) = width.checked_mul(height) else {
            return false;
        };
        // SAFETY: backing is a kernel-owned DMA allocation of width*height*4
        // bytes and `fb` covers `height` rows of stride `pitch`.
        let dst = unsafe { core::slice::from_raw_parts_mut(self.backing_cpu as *mut u32, count) };
        for y in dirty_y..height {
            let src_row = unsafe { core::slice::from_raw_parts(fb.add(y * pitch), width) };
            let dst_start = y * width;
            dst[dst_start..dst_start + width].copy_from_slice(src_row);
        }
        let dirty_rect = Rect {
            x: 0,
            y: dirty_y as u32,
            width: w,
            height: (height - dirty_y) as u32,
        };
        let offset = (dirty_y as u64) * (width as u64) * 4;
        self.gpu
            .base_mut()
            .transfer_to_host(self.resource, dirty_rect, offset)
            .is_ok()
            && self.gpu.base_mut().flush(self.resource, dirty_rect).is_ok()
    }
}

static VIRTIO_DISPLAY: Spinlock<Option<VirtioDisplay>> = Spinlock::new(None);

pub fn is_ready() -> bool {
    VIRTIO_DISPLAY.lock().is_some()
}

/// Active VirtIO-GPU scanout dimensions `(width, height)`, if initialized.
pub fn dimensions() -> Option<(u32, u32)> {
    VIRTIO_DISPLAY.lock().as_ref().map(VirtioDisplay::dimensions)
}

pub fn backend_status() -> Option<BackendStatus> {
    let guard = VIRTIO_DISPLAY.lock();
    guard.as_ref().map(|display| match display.virgl {
        Some(_) => BackendStatus {
            kind: BackendKind::VirtioGpuVirgl,
            level: AccelerationLevel::Gpu3d,
            initialized: true,
            capabilities: display.capabilities(),
            reason: "Virgl 3D context verified by clear/readback",
        },
        None => BackendStatus {
            kind: BackendKind::VirtioGpu2d,
            level: AccelerationLevel::Gpu2d,
            initialized: true,
            capabilities: display.capabilities(),
            reason: "Virtio-GPU 2D resource scanout verified",
        },
    })
}

pub fn present(pixels: &[u32], width: u32, height: u32) -> bool {
    VIRTIO_DISPLAY
        .lock()
        .as_mut()
        .is_some_and(|display| display.present(pixels, width, height))
}

pub fn present_regions(
    pixels: &[u32],
    width: u32,
    height: u32,
    regions: &[crate::compositor::surface::Rect],
) -> bool {
    VIRTIO_DISPLAY
        .lock()
        .as_mut()
        .is_some_and(|display| display.present_regions(pixels, width, height, regions))
}

pub fn present_linear_fb(
    fb: *const u32,
    width: usize,
    height: usize,
    pitch: usize,
    dirty_y: usize,
) -> bool {
    VIRTIO_DISPLAY
        .lock()
        .as_mut()
        .is_some_and(|display| display.present_linear_fb(fb, width, height, pitch, dirty_y))
}

/// Whether a verified Virgl 3D context is active.
pub fn virgl_active() -> bool {
    VIRTIO_DISPLAY
        .lock()
        .as_ref()
        .is_some_and(|display| display.virgl.is_some())
}

/// Expose a DMA-backed buffer as a 3D host resource attached to the boot
/// context.  Returns the resource handle.
pub fn create_virgl_resource(
    dma_addr: u64,
    size: u64,
    target: u32,
    bind: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
) -> Option<u32> {
    if dma_addr == 0 || size == 0 || size > u32::MAX as u64 {
        return None;
    }
    let mut guard = VIRTIO_DISPLAY.lock();
    let display = guard.as_mut()?;
    let state = display.virgl?;
    let resource = display
        .gpu
        .create_resource(
            target,
            pixel_format,
            bind,
            width,
            height,
            1,
            1,
            0,
            0,
            0,
        )
        .ok()?;
    let entry = MemEntry {
        addr: dma_addr,
        length: size as u32,
        padding: 0,
    };
    if display.gpu.attach_backing(resource, &[entry]).is_err()
        || display.gpu.attach_resource(state.context, resource).is_err()
    {
        let _ = display.gpu.destroy_resource(resource);
        return None;
    }
    Some(resource)
}

/// Detach and release a 3D resource created by [`create_virgl_resource`].
pub fn destroy_virgl_resource(resource: u32) -> bool {
    let mut guard = VIRTIO_DISPLAY.lock();
    let Some(display) = guard.as_mut() else {
        return false;
    };
    let Some(state) = display.virgl else {
        return false;
    };
    let detach = display.gpu.detach_resource(state.context, resource);
    let destroy = display.gpu.destroy_resource(resource);
    detach.is_ok() && destroy.is_ok()
}

/// Submit a Virgl command stream to the boot context.
pub fn submit_virgl_stream(stream: &[u32]) -> bool {
    let mut guard = VIRTIO_DISPLAY.lock();
    let Some(display) = guard.as_mut() else {
        return false;
    };
    let Some(state) = display.virgl else {
        return false;
    };
    display.gpu.submit_3d(state.context, stream).is_ok()
}

/// Transfer a rendered 3D resource back into its guest backing memory so the
/// CPU compositor can read the pixels.
pub fn readback_virgl_resource(resource: u32, width: u32, height: u32, stride: u32) -> bool {
    let mut guard = VIRTIO_DISPLAY.lock();
    let Some(display) = guard.as_mut() else {
        return false;
    };
    if display.virgl.is_none() {
        return false;
    }
    let box_ = Box3d {
        x: 0,
        y: 0,
        z: 0,
        w: width,
        h: height,
        d: 1,
    };
    // The transfer size must describe the real box; an overflowing
    // stride*height would otherwise saturate to u64::MAX and be passed to
    // the host as the transfer length.
    let Some(transfer_bytes) = stride.checked_mul(height) else {
        return false;
    };
    if stride < width.saturating_mul(4) {
        return false;
    }
    display
        .gpu
        .transfer_from_host_3d(resource, box_, 0, 0, stride, transfer_bytes)
        .is_ok()
}

/// Probe a Virgl clear on `resource` and return the first pixel.
fn virgl_probe_clear(
    gpu: &mut VirtioGpu3d<KernelControlQueue>,
    context: u32,
    resource: u32,
    backing: DmaPage,
    width: u32,
    height: u32,
    pixel_format: u32,
) -> Option<u32> {
    let mut stream = CommandStream::new();
    let mut handles = HandleAllocator::new();
    virgl::encode_clear(
        &mut stream,
        &mut handles,
        resource,
        pixel_format,
        width,
        height,
        [1.0, 0.0, 0.0, 1.0],
    )
    .ok()?;
    gpu.submit_3d(context, stream.words()).ok()?;
    let stride = width.checked_mul(4)?;
    gpu.transfer_from_host_3d(
        resource,
        Box3d {
            x: 0,
            y: 0,
            z: 0,
            w: 4,
            h: 4,
            d: 1,
        },
        0,
        0,
        stride,
        stride.checked_mul(height)?,
    )
    .ok()?;
    Some(read_u32(backing.cpu))
}

/// One clear probe: resource kind and color format.
struct ClearProbe {
    label: &'static str,
    format: u32,
    resource_3d: bool,
}

const CLEAR_PROBES: [ClearProbe; 3] = [
    ClearProbe {
        label: "3d-bgra",
        format: virgl::pipe::format::B8G8R8A8_UNORM,
        resource_3d: true,
    },
    ClearProbe {
        label: "3d-rgba",
        format: virgl::pipe::format::R8G8B8A8_UNORM,
        resource_3d: true,
    },
    ClearProbe {
        label: "2d-bgra",
        format: virgl::pipe::format::B8G8R8A8_UNORM,
        resource_3d: false,
    },
];

fn log_step(label: &str, result: bool) {
    serial::print("Virtio-GPU: probe ");
    serial::print(label);
    serial::println(if result { " ok" } else { " FAILED" });
}

/// Bring up and verify a Virgl context.
///
/// The engine is only accepted when a submitted clear becomes visible in the
/// resource content.  Because rendering into a resource created with
/// `RESOURCE_CREATE_3D` and into a classic 2D resource are distinct host
/// paths, and BGRA/RGBA surface formats take different swizzle paths, each
/// combination is probed and reported rather than assumed.
fn virgl_bring_up(gpu: &mut VirtioGpu3d<KernelControlQueue>) -> Result<VirglState, &'static str> {
    let mut capsets = [Capset {
        id: 0,
        max_version: 0,
        max_size: 0,
    }; 8];
    let mut count = 0;
    for index in 0..8u32 {
        match gpu.query_capset(index) {
            Ok(capset) => {
                if count < capsets.len() {
                    capsets[count] = capset;
                    count += 1;
                }
            }
            Err(_) => break,
        }
    }
    if count == 0 {
        return Err("device reported no 3D capset");
    }
    let (capset_id, wants_context_init) =
        choose_capset(&capsets[..count]).ok_or("no Virgl capset")?;
    let context_init =
        wants_context_init && gpu.features().0 & (1u64 << VIRTIO_GPU_F_CONTEXT_INIT) != 0;
    if wants_context_init && !context_init {
        return Err("VIRGL2 requires the CONTEXT_INIT feature");
    }
    let mut capset_data = [0u8; 1024];
    let capset_bytes = gpu.get_capset(capset_id, 1, &mut capset_data).unwrap_or(0);
    serial::print("Virtio-GPU: Virgl capset ");
    serial::print_u64(capset_id as u64);
    serial::print(" data ");
    serial::print_u64(capset_bytes as u64);
    serial::print(" bytes, max_version=");
    serial::print_u64(read_u32_from(&capset_data, 0).unwrap_or(0) as u64);
    serial::print(" glsl_level=");
    serial::print_u64(read_u32_from(&capset_data, 0x60).unwrap_or(0) as u64);
    serial::println("");

    let context = 1;
    gpu.create_context(context, capset_id, context_init, "aegis64")
        .map_err(|_| "Virgl context creation failed")?;
    let probe = match allocate_dma(64 * 64 * 4) {
        Ok(page) => page,
        Err(error) => {
            let _ = gpu.destroy_context(context);
            return Err(error);
        }
    };
    let width = 64u32;
    let height = 64u32;
    let entry = MemEntry {
        addr: probe.dma,
        length: width * height * 4,
        padding: 0,
    };

    let mut results = [0u32; CLEAR_PROBES.len()];
    // The probe page backs every probe resource.  Free it only after every
    // resource has been detached and destroyed; freeing it while the host
    // still references it would be a DMA use-after-free.
    let mut probe_backing_released = true;
    for (index, spec) in CLEAR_PROBES.iter().enumerate() {
        let pixel = (|| -> Option<u32> {
            if spec.resource_3d {
                let resource = gpu
                    .create_resource(
                        ::aegis3d::virgl::pipe::TEXTURE_2D,
                        spec.format,
                        BIND_RENDER_TARGET_SCANOUT,
                        width,
                        height,
                        1,
                        1,
                        0,
                        0,
                        0,
                    )
                    .ok()?;
                let attached = gpu.attach_backing(resource, &[entry]).is_ok()
                    && gpu.attach_resource(context, resource).is_ok();
                log_step(spec.label, attached);
                if !attached {
                    if gpu.destroy_resource(resource).is_err() {
                        probe_backing_released = false;
                    }
                    return None;
                }
                let pixel = virgl_probe_clear(
                    gpu,
                    context,
                    resource,
                    probe,
                    width,
                    height,
                    spec.format,
                );
                let detached = gpu.detach_resource(context, resource);
                let destroyed = gpu.destroy_resource(resource);
                serial::print("Virtio-GPU: probe teardown detach=");
                serial::print(if detached.is_ok() { "ok" } else { "err" });
                serial::print(" destroy=");
                serial::print(if destroyed.is_ok() { "ok" } else { "err" });
                serial::println("");
                if detached.is_err() || destroyed.is_err() {
                    probe_backing_released = false;
                }
                pixel
            } else {
                let resource = gpu
                    .base_mut()
                    .create_resource(width, height, format::B8G8R8A8_UNORM)
                    .ok()?;
                let attached = gpu.base_mut().attach_backing(resource, &[entry]).is_ok()
                    && gpu.attach_external_resource(context, resource).is_ok();
                log_step(spec.label, attached);
                if !attached {
                    if gpu.base_mut().destroy_resource(resource).is_err() {
                        probe_backing_released = false;
                    }
                    return None;
                }
                let pixel = virgl_probe_clear(
                    gpu,
                    context,
                    resource,
                    probe,
                    width,
                    height,
                    spec.format,
                );
                let detached = gpu.detach_external_resource(context, resource);
                let destroyed = gpu.base_mut().destroy_resource(resource);
                serial::print("Virtio-GPU: probe teardown detach=");
                serial::print(if detached.is_ok() { "ok" } else { "err" });
                serial::print(" destroy=");
                serial::print(if destroyed.is_ok() { "ok" } else { "err" });
                serial::println("");
                if detached.is_err() || destroyed.is_err() {
                    probe_backing_released = false;
                }
                pixel
            }
        })()
        .unwrap_or(0);
        results[index] = pixel;
    }
    if probe_backing_released {
        free_dma(probe, 64 * 64 * 4);
    } else {
        serial::println(
            "Virtio-GPU: probe backing kept reserved (resource teardown failed)",
        );
    }

    let red = |pixel: u32| {
        // Saturated alpha and exactly one saturated color channel (R).
        let rgb = pixel & 0x00ff_ffff;
        pixel & 0xff00_0000 == 0xff00_0000 && (rgb == 0x00ff_0000 || rgb == 0x0000_00ff)
    };
    for (spec, pixel) in CLEAR_PROBES.iter().zip(results.iter()) {
        serial::print("Virtio-GPU: Virgl clear ");
        serial::print(spec.label);
        serial::print("=0x");
        serial::print_hex(*pixel as u64);
        serial::println(if red(*pixel) { " (red)" } else { "" });
    }
    if !results.iter().any(|pixel| red(*pixel)) {
        let _ = gpu.destroy_context(context);
        return Err("Virgl clear did not reach the resource");
    }
    Ok(VirglState {
        context,
        capset_id,
    })
}

fn bring_up(device: &pci::PciDevice) -> Result<VirtioDisplay, &'static str> {
    match bring_up_inner(device) {
        Ok(display) => Ok(display),
        Err(reason) => {
            // Post-transport failures drop the queue (which resets the
            // device) before returning here.  Also revoke bus-master enable
            // so a failed probe leaves no DMA-capable owner behind.
            disable_bus_mastering(device);
            Err(reason)
        }
    }
}

fn bring_up_inner(device: &pci::PciDevice) -> Result<VirtioDisplay, &'static str> {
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
        return Err("Virtio modern PCI capabilities incomplete");
    }
    let mmio = map_virtio_bars(device, layout)?;
    let mut transport =
        VirtioPciModern::new(mmio, layout).map_err(|_| "Virtio transport rejected")?;

    // Negotiate Virgl (and CONTEXT_INIT, which a VIRGL2 context needs) only
    // when the device actually offers it.
    let device_features = transport
        .device_features()
        .map_err(|_| "Virtio feature read failed")?;
    let mut wanted = 0u64;
    if device_features & (1u64 << VIRTIO_GPU_F_VIRGL) != 0 {
        wanted |= 1u64 << VIRTIO_GPU_F_VIRGL;
        if device_features & (1u64 << VIRTIO_GPU_F_CONTEXT_INIT) != 0 {
            wanted |= 1u64 << VIRTIO_GPU_F_CONTEXT_INIT;
        }
    }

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
        index: CONTROL_QUEUE,
        size: QUEUE_SIZE,
        desc_addr: desc.dma,
        avail_addr: avail.dma,
        used_addr: used.dma,
    };
    let features = match transport.initialize(wanted, &[queue], 100_000) {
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
    let mut gpu = VirtioGpu3d::new(queue, features);

    let display = gpu
        .base_mut()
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
    let bytes = bgra8_bytes(width, height).ok_or("Virtio-GPU scanout size overflow")?;
    if bytes == 0 || bytes > u32::MAX as u64 {
        return Err("Virtio-GPU scanout size unsupported");
    }

    let mut backing = BackingDma::new(allocate_dma(bytes as usize)?, bytes as usize);
    let backing_dma = backing.page.dma;

    // Any failure below must stop the device (dropping `gpu` resets the
    // queue) before the backing page can be returned to the allocator.
    let configured = (|| -> Result<(u32, Option<VirglState>), &'static str> {
        let resource = gpu
            .base_mut()
            .create_resource(width, height, format::B8G8R8A8_UNORM)
            .map_err(|_| "Virtio-GPU resource creation failed")?;
        let entry = MemEntry {
            addr: backing_dma,
            length: bytes as u32,
            padding: 0,
        };
        gpu.base_mut()
            .attach_backing(resource, &[entry])
            .map_err(|_| "Virtio-GPU backing attachment failed")?;
        let rect = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        gpu.base_mut()
            .set_scanout(0, resource, rect)
            .map_err(|_| "Virtio-GPU scanout setup failed")?;
        gpu.base_mut()
            .transfer_to_host(resource, rect, 0)
            .map_err(|_| "Virtio-GPU resource transfer failed")?;
        gpu.base_mut()
            .flush(resource, rect)
            .map_err(|_| "Virtio-GPU resource flush failed")?;

        // Probe Virgl after the scanout resource exists so the two resource
        // id spaces can never collide, even if a probe resource leaks.
        gpu.reserve_resource_ids(gpu.base().next_resource_id());
        // A verified Virgl context provides the 3D engine for client draws;
        // the scanout resource stays on the proven 2D display contract.
        let virgl = if features.virgl() {
            match virgl_bring_up(&mut gpu) {
                Ok(state) => {
                    serial::print("Virtio-GPU: Virgl 3D context online, capset ");
                    serial::print_u64(state.capset_id as u64);
                    serial::println(" (clear/readback verified)");
                    Some(state)
                }
                Err(reason) => {
                    serial::print("Virtio-GPU: Virgl unavailable: ");
                    serial::println(reason);
                    None
                }
            }
        } else {
            None
        };
        Ok((resource, virgl))
    })();

    let (resource, virgl) = match configured {
        Ok(values) => values,
        Err(reason) => {
            // Drop the queue first: its Drop resets the device, after which
            // the backing guard may safely free the DMA page.
            drop(gpu);
            return Err(reason);
        }
    };
    backing.disarm();
    Ok(VirtioDisplay {
        gpu,
        resource,
        backing_cpu: backing.page.cpu,
        backing_dma,
        width,
        height,
        native_width: width,
        native_height: height,
        bytes,
        virgl,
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
            serial::print("Virtio-GPU: display online ");
            serial::print_u64(display.width as u64);
            serial::print("x");
            serial::print_u64(display.height as u64);
            serial::print(if display.virgl.is_some() {
                ", 3D virgl"
            } else {
                ", 2D"
            });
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
        use ::aegis3d::virtio_gpu::{negotiate, GpuFeatures};
        let device = (1u64 << 32) | 1;
        let negotiated = negotiate(device, 0, true).unwrap();
        assert_eq!(negotiated, GpuFeatures(1u64 << 32));
        assert!(!negotiated.supports_3d());
        let negotiated = negotiate(device, 1, true).unwrap();
        assert!(negotiated.supports_3d());
    }
}
