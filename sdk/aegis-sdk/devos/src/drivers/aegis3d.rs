//! Kernel adapter for the Aegis3D graphics core.
//!
//! This module owns the kernel-side service instance.  It reports only what
//! existing probes have actually established; PCI discovery alone is not
//! acceleration.

use ::aegis3d::abi::Aegis3dStats;
use ::aegis3d::adreno::{AdrenoPlatformDevice, AdrenoProbe};
use ::aegis3d::amd::{self, AmdProbeEvidence};
use ::aegis3d::capability::{Capabilities, DeviceIdentity};
use ::aegis3d::diagnostics::{DiagnosticReport, LineBuffer};
use ::aegis3d::driver::{BackendKind, BackendStatus};
use ::aegis3d::intel::{self, IntelProbeEvidence};
use ::aegis3d::memory::MemoryConfig;
use ::aegis3d::service::GraphicsService;

use crate::drivers::{gpu, gpu_accel, serial};
use crate::sync::Spinlock;

static AEGIS3D_SERVICE: Spinlock<Option<GraphicsService>> = Spinlock::new(None);

/// Platform evidence for a Qualcomm Adreno GPU.  No supported target
/// enumerates one yet; board/firmware code fills this in through
/// [`register_adreno_platform`] once it can provide a real register aperture.
static ADRENO_PROBE: Spinlock<AdrenoProbe> = Spinlock::new(AdrenoProbe::ABSENT);

/// Register the Adreno platform device discovered by board/firmware code.
///
/// This only records the aperture and interrupt; bring-up (power, clocks,
/// SMMU, GMU firmware, GPU ID) is evaluated separately by the Aegis3D Adreno
/// backend, which still advertises no 3D capability.  Returns `false` when a
/// device was already registered.
#[allow(dead_code)] // No supported target enumerates an Adreno device yet.
pub fn register_adreno_platform(device: AdrenoPlatformDevice) -> bool {
    let mut probe = ADRENO_PROBE.lock();
    if probe.platform.is_some() {
        return false;
    }
    probe.platform = Some(device);
    true
}

fn adreno_probe() -> AdrenoProbe {
    *ADRENO_PROBE.lock()
}

fn detect_backend() -> BackendStatus {
    // Never nest GPU and GPU_3D locks: other paths take GPU_3D then GPU.
    let (accel_kind, vendor_id, device_id, mmio_base, forcewake, ring_verified) = {
        let engine = gpu_accel::GPU_3D.lock();
        (
            engine.gpu_type,
            engine.vendor_id,
            engine.device_id,
            engine.mmio_base,
            engine.forcewake_acked,
            engine.bcs_probe_verified,
        )
    };
    let (display_kind, display_ready) = {
        let controller = gpu::GPU.lock();
        (controller.gpu_type, controller.is_ready)
    };

    match accel_kind {
        gpu_accel::AccelGpuType::Igd => {
            let device = intel::lookup_device(device_id)
                .unwrap_or_else(|| intel::discovered_device(device_id));
            let evidence = IntelProbeEvidence {
                pci_present: vendor_id == intel::INTEL_PCI_VENDOR,
                mmio_mapped: mmio_base != 0,
                forcewake_acked: forcewake,
                // The existing probe does not expose a separate GGTT
                // verification result, so do not claim one.
                ggtt_verified: false,
                ggtt_bytes: 0,
                ring_verified,
                // The existing probe tears its ring down after the marker.
                persistent_queue: false,
                display_configured: display_ready && display_kind == gpu::GpuType::IntelHd,
            };
            intel::backend_status(device, evidence)
        }
        gpu_accel::AccelGpuType::Radeongd => amd::backend_status(
            amd::discovered_device(device_id),
            AmdProbeEvidence {
                pci_present: vendor_id == amd::AMD_PCI_VENDOR,
                mmio_mapped: mmio_base != 0,
                ..AmdProbeEvidence::default()
            },
        ),
        gpu_accel::AccelGpuType::Nvgd => BackendStatus::unavailable(
            BackendKind::None,
            Capabilities::unverified(DeviceIdentity::new(vendor_id, device_id, 0)),
            "NVIDIA GPU detected; Aegis3D NVIDIA backend is not implemented",
        ),
        gpu_accel::AccelGpuType::None => {
            // A verified Virtio 2D scanout takes precedence for reporting even
            // when a Bochs VBE console was selected first.  3D draws still use
            // the software rasterizer advertised in the same capability set.
            if let Some(status) = crate::drivers::virtio_gpu::backend_status() {
                status
            } else {
                let _ = display_kind;
                BackendStatus::software(Capabilities::software())
            }
        }
    }
}

pub fn init() {
    if AEGIS3D_SERVICE.lock().is_some() {
        return;
    }
    // Probe the virtual GPU before selecting the Aegis3D backend.  Failure
    // leaves the existing VBE/software display untouched.
    let _ = crate::drivers::virtio_gpu::init();
    let backend = detect_backend();
    // A registered Adreno platform is reported even though it cannot be the
    // selected backend yet: a blocked hardware path must stay visible instead
    // of silently disappearing into the software fallback.
    let adreno = adreno_probe();
    if adreno.is_candidate() {
        let status = adreno.status();
        serial::print("Aegis3D: adreno platform detected; level=");
        serial::print(status.level_name());
        serial::print(" hardware-acceleration=");
        serial::println(if status.hardware_accelerated() {
            "yes"
        } else {
            "no"
        });
        serial::print("Aegis3D: adreno reason=");
        serial::println(status.reason);
    }
    let config = MemoryConfig {
        va_base: 0x1_0000_0000,
        va_size: 4 * 1024 * 1024 * 1024,
        max_total_bytes: 256 * 1024 * 1024,
        max_owner_bytes: 64 * 1024 * 1024,
        max_owner_buffers: 64,
    };
    let service = match GraphicsService::new(config, backend) {
        Ok(service) => service,
        Err(code) => {
            serial::print("Aegis3D: hardware backend rejected (");
            serial::print_i64(code as i64);
            serial::println("); trying software backend");
            match GraphicsService::software(config) {
                Ok(service) => service,
                Err(fallback) => {
                    serial::print("Aegis3D: software backend unavailable (");
                    serial::print_i64(fallback as i64);
                    serial::println(")");
                    return;
                }
            }
        }
    };

    let status = service.backend();
    serial::print("Aegis3D: backend=");
    serial::print(status.kind.name());
    serial::print(" level=");
    serial::print(status.level_name());
    serial::print(" hardware-acceleration=");
    serial::println(if status.hardware_accelerated() {
        "yes"
    } else {
        "no"
    });
    if !status.hardware_accelerated() {
        serial::print("Aegis3D: reason=");
        serial::println(status.reason);
    }
    *AEGIS3D_SERVICE.lock() = Some(service);
    #[cfg(debug_assertions)]
    {
        let _ = self_test();
    }
}

pub fn is_initialized() -> bool {
    AEGIS3D_SERVICE.lock().is_some()
}

pub fn backend_status() -> Option<BackendStatus> {
    AEGIS3D_SERVICE.lock().as_ref().map(|s| s.backend())
}

pub fn hardware_accelerated() -> bool {
    backend_status().is_some_and(|s| s.hardware_accelerated())
}

pub fn stats() -> Aegis3dStats {
    AEGIS3D_SERVICE
        .lock()
        .as_ref()
        .map(|s| s.stats())
        .unwrap_or_default()
}

pub fn diagnostics<const N: usize>() -> LineBuffer<N> {
    let mut buffer = {
        let guard = AEGIS3D_SERVICE.lock();
        match guard.as_ref() {
            Some(service) => DiagnosticReport::from_service(service).render_to_buffer::<N>(),
            None => LineBuffer::new(),
        }
    };
    append_adreno_diagnostics(&mut buffer);
    buffer
}

/// The Adreno candidate is reported even when it is not the selected backend,
/// so a Qualcomm platform is diagnosable instead of silently falling back.
fn append_adreno_diagnostics<const N: usize>(buffer: &mut LineBuffer<N>) {
    use core::fmt::Write;
    let probe = adreno_probe();
    let status = probe.status();
    match probe.platform {
        Some(dev) => {
            let _ = writeln!(
                buffer,
                "adreno: platform mmio=0x{:x}+0x{:x} irq={} level={} ({})",
                dev.reg_base,
                dev.reg_size,
                dev.irq,
                status.level_name(),
                status.reason
            );
        }
        None => {
            let _ = writeln!(
                buffer,
                "adreno: platform not discovered; level={} ({})",
                status.level_name(),
                status.reason
            );
        }
    }
}

/// Run a service operation under the kernel lock.  Callers must not retain
/// user pointers inside the closure; copy through `uaccess` first.
pub fn with_service<R>(f: impl FnOnce(&mut GraphicsService) -> R) -> Option<R> {
    let mut guard = AEGIS3D_SERVICE.lock();
    guard.as_mut().map(f)
}

/* =========================================================================
 * Ring-3 transport (native GPU syscall 0x1008, ABI v1)
 * ========================================================================= */

use ::aegis3d::abi::{opcode, Aegis3dSurfaceRequest, Handle, PixelFormat, StatusCode};
use ::aegis3d::command::{Command, FenceState};
use ::aegis3d::memory::{align_up, Backing, BufferDesc, MemoryClass, PAGE_SIZE};
use ::aegis3d::service::{VirglBufferView, VirglSink};

use crate::drivers::dma;
use crate::drivers::pit;
use crate::kernel::posix;
use crate::kernel::task;
use crate::kernel::uaccess;

const MAX_DMA_BACKING: u64 = 64 * 1024 * 1024;
const MAX_CONTEXT_BACKINGS: usize = 64;
const MAX_PROCESS_BACKINGS: usize = 1024;
const DRAW_TIMEOUT_TICKS: u64 = 100;
const MAX_WAIT_TICKS: u64 = 1000;

fn map_status(code: StatusCode) -> i64 {
    match code {
        StatusCode::Ok => 0,
        StatusCode::InvalidArgument => -posix::EINVAL,
        StatusCode::InvalidHandle => -posix::EINVAL,
        StatusCode::PermissionDenied => -posix::EPERM,
        StatusCode::QuotaExceeded => -posix::ENOSPC,
        StatusCode::OutOfMemory => -posix::ENOMEM,
        StatusCode::OutOfRange => -posix::EINVAL,
        StatusCode::Busy => -posix::EBUSY,
        StatusCode::Timeout => -posix::EAGAIN,
        StatusCode::Unsupported => -posix::EOPNOTSUPP,
        StatusCode::DeviceLost => -posix::EIO,
        StatusCode::CorruptCommand => -posix::EINVAL,
        StatusCode::InvalidState => -posix::EBUSY,
        StatusCode::AlreadyMapped => -posix::EBUSY,
        StatusCode::NotMapped => -posix::EFAULT,
        StatusCode::BackendUnavailable => -posix::ENODEV,
    }
}

fn service_call<T>(
    f: impl FnOnce(&mut GraphicsService) -> Result<T, StatusCode>,
) -> Result<T, i64> {
    with_service(f).ok_or(-posix::ENODEV)?.map_err(map_status)
}

fn handle(value: u64) -> Result<Handle, i64> {
    let raw = u32::try_from(value).map_err(|_| -posix::EOVERFLOW)?;
    if raw == 0 {
        return Err(-posix::EINVAL);
    }
    Ok(Handle(raw))
}

fn copy_struct_from_user<T: Copy + Default>(source: u64) -> Result<T, i64> {
    if source == 0 {
        return Err(-posix::EFAULT);
    }
    let mut value = T::default();
    let bytes = unsafe {
        core::slice::from_raw_parts_mut(&mut value as *mut T as *mut u8, core::mem::size_of::<T>())
    };
    uaccess::copy_from_user(source, bytes)?;
    Ok(value)
}

fn copy_struct_to_user<T>(value: &T, destination: u64) -> Result<(), i64> {
    let bytes = unsafe {
        core::slice::from_raw_parts(value as *const T as *const u8, core::mem::size_of::<T>())
    };
    uaccess::copy_to_user(bytes, destination)
}

fn free_backing(backing: Backing) {
    if backing.bytes != 0 {
        // SAFETY: backing was produced by dma::alloc_coherent and is owned by
        // this adapter; it is freed exactly once after unbinding.
        unsafe {
            dma::free_coherent(backing.cpu_addr as *mut u8, backing.bytes as usize);
        }
    }
}

fn free_backings(backings: &[Backing]) {
    for backing in backings {
        free_backing(*backing);
    }
}

fn memory_class(value: u64) -> Option<MemoryClass> {
    Some(match value {
        0 => MemoryClass::System,
        1 => MemoryClass::Shared,
        2 => MemoryClass::DeviceLocal,
        3 => MemoryClass::Stolen,
        _ => return None,
    })
}

fn allocate_backed_buffer(
    context: Handle,
    size: u64,
    usage: u32,
    memory: MemoryClass,
    alignment: u64,
) -> Result<Handle, i64> {
    if size == 0 || size > MAX_DMA_BACKING || usage == 0 {
        return Err(-posix::EINVAL);
    }
    let desc = BufferDesc {
        size,
        alignment,
        usage,
        memory,
        format: 0,
    };
    let buffer = service_call(|s| s.allocate_buffer(context, desc))?;
    let bytes = match align_up(size, PAGE_SIZE) {
        Some(value) if value <= MAX_DMA_BACKING => value as usize,
        _ => {
            let _ = service_call(|s| s.free_buffer(context, buffer));
            return Err(-posix::EOVERFLOW);
        }
    };
    // SAFETY: kernel-owned coherent DMA allocation, zeroed by the driver
    // helper and bounded by the checked size above.
    let allocated = unsafe { dma::alloc_coherent(bytes) };
    let Some((pointer, dma_address)) = allocated else {
        let _ = service_call(|s| s.free_buffer(context, buffer));
        return Err(-posix::ENOMEM);
    };
    let backing = Backing {
        cpu_addr: pointer as u64,
        dma_addr: dma_address,
        bytes: bytes as u64,
    };
    match service_call(|s| s.bind_buffer_backing(context, buffer, backing)) {
        Ok(()) => Ok(buffer),
        Err(error) => {
            // SAFETY: the allocation failed to bind and is still owned here.
            unsafe { dma::free_coherent(pointer, bytes) };
            let _ = service_call(|s| s.free_buffer(context, buffer));
            Err(error)
        }
    }
}

fn free_backed_buffer(context: Handle, buffer: Handle) -> Result<(), i64> {
    match service_call(|s| s.free_buffer_with_backing(context, buffer)) {
        Ok(backing) => {
            if let Some(backing) = backing {
                free_backing(backing);
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn execute_draw(
    context: Handle,
    pipeline: Handle,
    vertex_buffer: Handle,
    surface: Handle,
    count: u32,
    tick: u64,
) -> Result<Handle, i64> {
    service_call(|s| {
        let cb = s.create_command_buffer(context)?;
        s.push_command(context, cb, Command::set_pipeline(pipeline))?;
        s.push_command(
            context,
            cb,
            Command::draw(vertex_buffer, 0, count, 1, surface),
        )?;
        s.validate_command_buffer(context, cb)?;
        let fence = s.submit(context, cb, tick, DRAW_TIMEOUT_TICKS)?;
        // A verified 3D backend executes through Virgl; otherwise the CPU
        // reference rasterizer runs the batch.  Both paths consume the same
        // validated command buffer.
        let executed = if s.backend().level == ::aegis3d::driver::AccelerationLevel::Gpu3d {
            let mut sink = KernelVirglSink::new(context);
            s.execute_virgl(context, cb, &mut sink).map(|_| ())
        } else {
            s.execute_software(context, cb).map(|_| ())
        };
        match executed {
            Ok(()) => {
                s.complete(context, fence, tick)?;
                Ok(fence)
            }
            Err(error) => {
                let _ = s.recover_context(context, tick);
                Err(error)
            }
        }
    })
}

/// Service buffers exposed as Virtio-GPU 3D resources for one command batch.
///
/// Resources live for the duration of the batch: the final readback transfer
/// completes before the sink is dropped, and teardown then detaches and
/// releases each host resource.
struct KernelVirglSink {
    owner: Handle,
    entries: [VirglResourceEntry; MAX_VIRGL_RESOURCES],
    len: usize,
}

const MAX_VIRGL_RESOURCES: usize = 16;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct VirglResourceEntry {
    buffer: u32,
    resource: u32,
    width: u32,
    height: u32,
    stride: u32,
}

impl KernelVirglSink {
    fn new(owner: Handle) -> Self {
        Self {
            owner,
            entries: [VirglResourceEntry::default(); MAX_VIRGL_RESOURCES],
            len: 0,
        }
    }

    fn find(&self, buffer: u32) -> Option<VirglResourceEntry> {
        self.entries[..self.len]
            .iter()
            .find(|entry| entry.buffer == buffer)
            .copied()
    }
}

fn virgl_surface_format(format: PixelFormat) -> Option<u32> {
    use ::aegis3d::virgl::pipe::format as virgl;
    Some(match format {
        PixelFormat::Rgba8Unorm => virgl::R8G8B8A8_UNORM,
        PixelFormat::Bgra8Unorm => virgl::B8G8R8A8_UNORM,
        PixelFormat::R8Unorm => virgl::R8_UNORM,
        PixelFormat::Rg8Unorm => virgl::R8G8_UNORM,
        PixelFormat::Depth32Float | PixelFormat::Invalid => return None,
    })
}

impl VirglSink for KernelVirglSink {
    fn resource(
        &mut self,
        owner: Handle,
        view: VirglBufferView,
    ) -> Result<u32, StatusCode> {
        if owner != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if let Some(entry) = self.find(view.id.0) {
            return Ok(entry.resource);
        }
        if self.len >= self.entries.len() || view.backing.bytes == 0 {
            return Err(StatusCode::OutOfMemory);
        }
        let is_target = view.width != 0 && view.height != 0;
        let (target, bind, pixel_format, width, height) = if is_target {
            let pixel_format =
                virgl_surface_format(view.format).ok_or(StatusCode::InvalidArgument)?;
            (
                ::aegis3d::virgl::pipe::TEXTURE_2D,
                ::aegis3d::virgl::pipe::bind::RENDER_TARGET,
                pixel_format,
                view.width,
                view.height,
            )
        } else {
            // Raw byte buffer: R8 gives one byte per "pixel".
            (
                ::aegis3d::virgl::pipe::BUFFER,
                ::aegis3d::virgl::pipe::bind::VERTEX_BUFFER,
                ::aegis3d::virgl::pipe::format::R8_UNORM,
                view.backing.bytes.min(u32::MAX as u64) as u32,
                1,
            )
        };
        let resource = crate::drivers::virtio_gpu::create_virgl_resource(
            view.backing.dma_addr,
            view.backing.bytes,
            target,
            bind,
            width,
            height,
            pixel_format,
        )
        .ok_or(StatusCode::BackendUnavailable)?;
        self.entries[self.len] = VirglResourceEntry {
            buffer: view.id.0,
            resource,
            width: if is_target { view.width } else { 0 },
            height: if is_target { view.height } else { 0 },
            stride: if is_target { view.stride } else { 0 },
        };
        self.len += 1;
        Ok(resource)
    }

    fn submit(
        &mut self,
        owner: Handle,
        stream: &[u32],
        readback: &[Handle],
    ) -> Result<(), StatusCode> {
        if owner != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if !crate::drivers::virtio_gpu::submit_virgl_stream(stream) {
            return Err(StatusCode::BackendUnavailable);
        }
        // Bring rendered pixels back to guest memory for the compositor.
        for id in readback {
            let entry = self.find(id.0).ok_or(StatusCode::InvalidHandle)?;
            if entry.width == 0
                || !crate::drivers::virtio_gpu::readback_virgl_resource(
                    entry.resource,
                    entry.width,
                    entry.height,
                    entry.stride,
                )
            {
                return Err(StatusCode::DeviceLost);
            }
        }
        Ok(())
    }
}

impl Drop for KernelVirglSink {
    fn drop(&mut self) {
        for entry in &self.entries[..self.len] {
            crate::drivers::virtio_gpu::destroy_virgl_resource(entry.resource);
        }
    }
}

/// Dispatch a Ring-3 Aegis3D request. `pid`/`uid` are the authenticated
/// identity of the calling task, never user-supplied values.
pub fn dispatch_syscall(
    operation: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    pid: u32,
    uid: u16,
) -> i64 {
    let tick = pit::get_ticks();
    let op = operation as u32;
    let result: Result<i64, i64> = match op {
        opcode::QUERY_DEVICE => {
            if a2 == 0 {
                Err(-posix::EFAULT)
            } else {
                let info = match with_service(|s| s.device_info()) {
                    Some(info) => info,
                    None => return -posix::ENODEV,
                };
                copy_struct_to_user(&info, a2).map(|()| 0)
            }
        }
        opcode::CONTEXT_CREATE => service_call(|s| {
            s.create_context(pid, uid as u32, a2, a3, tick)
                .map(|context| context.0 as i64)
        }),
        opcode::CONTEXT_DESTROY => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let mut backings = [Backing::default(); MAX_CONTEXT_BACKINGS];
            let result = service_call(|s| s.destroy_context_collecting(context, &mut backings));
            // Free any backing the service detached even if teardown reported
            // an error after collection.
            free_backings(&backings);
            result.map(|(released, _)| released as i64)
        }
        opcode::BUFFER_ALLOC => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let usage = match u32::try_from(a4) {
                Ok(value) if value != 0 => value,
                _ => return -posix::EINVAL,
            };
            let memory = match memory_class(a5) {
                Some(value) => value,
                None => return -posix::EINVAL,
            };
            let alignment = if a6 == 0 { PAGE_SIZE } else { a6 };
            Ok(
                allocate_backed_buffer(context, a3, usage, memory, alignment)
                    .map(|buffer| buffer.0 as i64)
                    .unwrap_or_else(|error| error),
            )
        }
        opcode::BUFFER_FREE => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let buffer = match handle(a3) {
                Ok(value) => value,
                Err(error) => return error,
            };
            Ok(free_backed_buffer(context, buffer)
                .map(|()| 0)
                .unwrap_or_else(|error| error))
        }
        opcode::BUFFER_WRITE | opcode::BUFFER_READ => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let buffer = match handle(a3) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let user = a5;
            let length = match usize::try_from(a6) {
                Ok(0) | Err(_) => return -posix::EINVAL,
                Ok(value) => value,
            };
            if a4.checked_add(a6).is_none() {
                return -posix::EOVERFLOW;
            }
            let write = op == opcode::BUFFER_WRITE;
            if let Err(error) =
                service_call(|s| s.validate_buffer_access(context, buffer, a4, a6, write))
            {
                return error;
            }
            let backing = match service_call(|s| s.map_buffer(context, buffer)) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let address = match backing.cpu_addr.checked_add(a4) {
                Some(value) => value,
                None => {
                    let _ = service_call(|s| s.unmap_buffer(context, buffer));
                    return -posix::EOVERFLOW;
                }
            };
            if a4.saturating_add(a6) > backing.bytes || length > isize::MAX as usize {
                let _ = service_call(|s| s.unmap_buffer(context, buffer));
                return -posix::EINVAL;
            }
            // SAFETY: the service validated offset+length against an
            // owned buffer backed by this DMA allocation; the slice is
            // bounded to the backing size.
            let kernel = unsafe { core::slice::from_raw_parts_mut(address as *mut u8, length) };
            let copy_result = if write {
                uaccess::copy_from_user(user, kernel)
            } else {
                uaccess::copy_to_user(kernel, user)
            };
            let _ = service_call(|s| s.unmap_buffer(context, buffer));
            match copy_result {
                Ok(()) => Ok(length as i64),
                Err(error) => Err(error),
            }
        }
        opcode::SURFACE_CREATE => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let request: Aegis3dSurfaceRequest = match copy_struct_from_user(a3) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let buffer = match handle(request.buffer as u64) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let format = match PixelFormat::from_u32(request.format) {
                Some(value) => value,
                None => return -posix::EINVAL,
            };
            service_call(|s| {
                s.create_surface(
                    context,
                    buffer,
                    request.width,
                    request.height,
                    request.stride,
                    format,
                )
                .map(|surface| surface.0 as i64)
            })
        }
        opcode::PIPELINE_CREATE => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let stages = match u32::try_from(a3) {
                Ok(value) => value,
                Err(_) => return -posix::EOVERFLOW,
            };
            service_call(|s| {
                s.create_pipeline(context, stages, a4, a5)
                    .map(|pipeline| pipeline.0 as i64)
            })
        }
        opcode::DRAW => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let pipeline = match handle(a3) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let vertex_buffer = match handle(a4) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let surface = match handle(a5) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let count = match u32::try_from(a6) {
                Ok(value) if value >= 3 => value,
                _ => return -posix::EINVAL,
            };
            Ok(
                execute_draw(context, pipeline, vertex_buffer, surface, count, tick)
                    .map(|fence| fence.0 as i64)
                    .unwrap_or_else(|error| error),
            )
        }
        opcode::FENCE_WAIT => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let fence = match handle(a3) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let timeout = a4.min(MAX_WAIT_TICKS);
            let deadline = tick.saturating_add(timeout);
            loop {
                let now = pit::get_ticks();
                let state = match service_call(|s| s.poll(context, fence, now)) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match state {
                    FenceState::Completed => return 0,
                    FenceState::TimedOut => return -posix::EAGAIN,
                    FenceState::Faulted => return -posix::EIO,
                    _ => {}
                }
                if now >= deadline {
                    return -posix::EAGAIN;
                }
                task::yield_now();
            }
        }
        opcode::PRESENT => {
            let context = match handle(a2) {
                Ok(value) => value,
                Err(error) => return error,
            };
            let surface = match handle(a3) {
                Ok(value) => value,
                Err(error) => return error,
            };
            if a4 != 0 {
                let fence = match handle(a4) {
                    Ok(value) => value,
                    Err(error) => return error,
                };
                match service_call(|s| s.poll(context, fence, tick)) {
                    Ok(FenceState::Completed) => {}
                    Ok(_) => return -posix::EAGAIN,
                    Err(error) => return error,
                }
            }
            service_call(|s| s.present_surface(context, surface)).map(|()| 0)
        }
        opcode::GET_STATS => {
            if a2 == 0 {
                Err(-posix::EFAULT)
            } else {
                let stats: Aegis3dStats = match with_service(|s| s.stats()) {
                    Some(stats) => stats,
                    None => return -posix::ENODEV,
                };
                copy_struct_to_user(&stats, a2).map(|()| 0)
            }
        }
        opcode::GET_DIAGNOSTICS => {
            let report = diagnostics::<4096>();
            let bytes = report.as_str().as_bytes();
            if a2 == 0 {
                Ok(bytes.len() as i64)
            } else {
                let length = bytes.len().min(usize::try_from(a3).unwrap_or(0));
                match uaccess::copy_to_user(&bytes[..length], a2) {
                    Ok(()) => Ok(length as i64),
                    Err(error) => Err(error),
                }
            }
        }
        _ => Err(-posix::EINVAL),
    };
    result.unwrap_or_else(|error| error)
}

/// Release every Aegis3D context owned by a terminating application and free
/// its DMA backing. Safe to call when no context exists.
pub fn release_process(pid: u32) -> i64 {
    if pid == 0 {
        return 0;
    }
    let tick = pit::get_ticks();
    let mut backings = [Backing::default(); MAX_PROCESS_BACKINGS];
    let result = service_call(|s| s.release_process(pid, tick, &mut backings));
    free_backings(&backings);
    match result {
        Ok((contexts, _)) => contexts as i64,
        Err(_) => -1,
    }
}

/// Boot-time exercise of the complete software path: DMA-backed buffers,
/// command validation, fence submission/completion, triangle rasterization,
/// readback and teardown.  Debug kernels run this once during Aegis3D init.
#[cfg(debug_assertions)]
pub fn self_test() -> bool {
    use ::aegis3d::raster::RasterVertex;
    use ::aegis3d::shader::{Vec4, ONE};

    let tick = pit::get_ticks();
    let owner_id = task::get_current_task_id().max(1);
    let features = match with_service(|s| s.capabilities().features) {
        Some(features) => features,
        None => return false,
    };
    let context =
        match service_call(|s| s.create_context(owner_id, 0, features, 8 * 1024 * 1024, tick)) {
            Ok(context) => context,
            Err(error) => {
                serial::print("Aegis3D: self-test context failed ");
                serial::print_i64(error);
                serial::println("");
                return false;
            }
        };

    let mut vertex_buffer = Handle::INVALID;
    let mut target_buffer = Handle::INVALID;
    let mut stage = "vertex-alloc";
    let outcome = (|| -> Result<u64, i64> {
        vertex_buffer = allocate_backed_buffer(
            context,
            4096,
            ::aegis3d::memory::usage::VERTEX,
            MemoryClass::Shared,
            PAGE_SIZE,
        )?;
        stage = "target-alloc";
        target_buffer = allocate_backed_buffer(
            context,
            8192,
            ::aegis3d::memory::usage::RENDER_TARGET | ::aegis3d::memory::usage::TRANSFER_DST,
            MemoryClass::Shared,
            PAGE_SIZE,
        )?;

        stage = "vertex-map";
        let vertices = service_call(|s| s.map_buffer(context, vertex_buffer))?;
        if vertices.bytes < 3 * core::mem::size_of::<RasterVertex>() as u64 {
            return Err(-posix::ENOMEM);
        }
        // SAFETY: kernel-owned, page-aligned DMA memory that is at least
        // three RasterVertex records; the mapping is released below.
        unsafe {
            let pointer = vertices.cpu_addr as *mut RasterVertex;
            pointer.write(RasterVertex::new(
                Vec4::new(-ONE, -ONE, 0, ONE),
                Vec4::new(ONE, 0, 0, ONE),
                Vec4::ZERO,
            ));
            pointer.add(1).write(RasterVertex::new(
                Vec4::new(3 * ONE, -ONE, 0, ONE),
                Vec4::new(ONE, 0, 0, ONE),
                Vec4::ZERO,
            ));
            pointer.add(2).write(RasterVertex::new(
                Vec4::new(-ONE, 3 * ONE, 0, ONE),
                Vec4::new(ONE, 0, 0, ONE),
                Vec4::ZERO,
            ));
        }
        stage = "vertex-unmap";
        service_call(|s| s.unmap_buffer(context, vertex_buffer))?;

        stage = "surface";
        let surface = service_call(|s| {
            s.create_surface(context, target_buffer, 32, 32, 128, PixelFormat::Rgba8Unorm)
        })?;
        stage = "pipeline";
        let pipeline = service_call(|s| s.create_pipeline(context, 3, 0, 0x5e1f_7e57))?;
        stage = "draw";
        let _fence = execute_draw(context, pipeline, vertex_buffer, surface, 3, tick)?;

        stage = "target-map";
        let target = service_call(|s| s.map_buffer(context, target_buffer))?;
        if target.bytes < 32 * 128 {
            return Err(-posix::ENOMEM);
        }
        // SAFETY: the target is at least one 32x32 RGBA surface and the
        // rasterizer completed before this read.
        let pixel = unsafe { *((target.cpu_addr as *const u32).add(16 * 32 + 16)) };
        stage = "target-unmap";
        service_call(|s| s.unmap_buffer(context, target_buffer))?;
        if pixel == 0 {
            return Err(-posix::EIO);
        }
        Ok(pixel as u64)
    })();

    if vertex_buffer.is_valid() {
        let _ = free_backed_buffer(context, vertex_buffer);
    }
    if target_buffer.is_valid() {
        let _ = free_backed_buffer(context, target_buffer);
    }
    let mut backings = [Backing::default(); MAX_CONTEXT_BACKINGS];
    let cleanup = service_call(|s| s.destroy_context_collecting(context, &mut backings));
    free_backings(&backings);

    match (outcome, cleanup) {
        (Ok(pixel), Ok(_)) => {
            serial::print("Aegis3D: software self-test PASS pixel=0x");
            serial::print_hex(pixel);
            serial::println("");
            true
        }
        (Err(error), _) => {
            serial::print("Aegis3D: software self-test FAILED at ");
            serial::print(stage);
            serial::print(" (");
            serial::print_i64(error);
            serial::println(")");
            false
        }
        (_, Err(error)) => {
            serial::print("Aegis3D: self-test cleanup FAILED ");
            serial::print_i64(error);
            serial::println("");
            false
        }
    }
}
