//! Trusted graphics service: ownership, quota, validation, submission and
//! recovery.  This is the kernel-side policy layer; hardware backends only
//! execute command batches that the service has accepted.

use crate::abi::{
    Aegis3dDeviceInfo, Aegis3dFault, Aegis3dStats, BufferId, ContextId, FenceId, Handle,
    PipelineId, StatusCode, SurfaceId,
};
use crate::capability::{feature, Capabilities};
use crate::command::{
    BatchSummary, BufferState, Command, CommandBuffer, FencePool, FenceState, ResourceValidator,
};
use crate::context::{
    stage, Context, ContextState, Pipeline, PipelineState, Surface, SurfaceState, MAX_CONTEXTS,
    MAX_PIPELINES, MAX_SURFACES,
};
use crate::driver::AccelerationLevel;
use crate::driver::BackendStatus;
use crate::memory::{Backing, BufferDesc, GpuMemoryManager, MemoryConfig, MemoryStats};
use crate::raster::{self, BlendMode, DrawStats, RasterVertex, SoftwareTarget};
use crate::shader::library;
use alloc::boxed::Box;
use alloc::vec::Vec;

pub const MAX_COMMAND_BUFFERS: usize = 64;
pub const MAX_FAULTS: usize = 16;
pub const SOFTWARE_MAX_VERTICES: u32 = 4096;
pub const SOFTWARE_MAX_PIXELS: u64 = 512 * 512;
pub const SOFTWARE_VERTEX_STRIDE: u64 = crate::command::SOFTWARE_VERTEX_STRIDE;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SoftwareDrawStats {
    pub draws: u32,
    pub triangles: u64,
    pub pixels: u64,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Submission {
    pub fence: u32,
    pub command_buffer: u32,
    pub owner: ContextId,
}

/// One buffer exposed to the Virgl backend as a host resource.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VirglBufferView {
    pub id: BufferId,
    pub backing: crate::memory::Backing,
    pub size: u64,
    pub usage: u32,
    /// Render-target geometry (zero for non-surface buffers).
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: crate::abi::PixelFormat,
}

/// Host-side Virgl resource manager and submitter, implemented by the kernel
/// adapter.  The service only hands over buffers that the memory manager
/// already validated for the owner.
pub trait VirglSink {
    /// Return (creating if necessary) the host resource for a buffer.
    fn resource(&mut self, owner: ContextId, view: VirglBufferView) -> Result<u32, StatusCode>;
    /// Submit a Virgl command stream; `readback` lists buffers whose host
    /// contents must be transferred back to guest memory afterwards.
    fn submit(
        &mut self,
        owner: ContextId,
        stream: &[u32],
        readback: &[BufferId],
    ) -> Result<(), StatusCode>;
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct VirglStats {
    pub draws: u32,
    pub submitted_dwords: u64,
}

pub struct GraphicsService {
    backend: BackendStatus,
    memory: GpuMemoryManager,
    contexts: [Option<Context>; MAX_CONTEXTS],
    surfaces: [Option<Surface>; MAX_SURFACES],
    pipelines: [Option<Pipeline>; MAX_PIPELINES],
    command_buffers: [Option<Box<CommandBuffer>>; MAX_COMMAND_BUFFERS],
    submissions: [Option<Submission>; MAX_COMMAND_BUFFERS],
    fences: FencePool,
    next_handle: u32,
    faults: [Aegis3dFault; MAX_FAULTS],
    fault_count: u64,
    fault_head: usize,
    rejected_commands: u64,
    submissions_total: u64,
}

impl GraphicsService {
    pub fn new(config: MemoryConfig, backend: BackendStatus) -> Result<Self, StatusCode> {
        backend
            .capabilities
            .validate()
            .map_err(|_| StatusCode::InvalidArgument)?;
        let memory = GpuMemoryManager::new(config)?;
        Ok(Self {
            backend,
            memory,
            contexts: [None; MAX_CONTEXTS],
            surfaces: [None; MAX_SURFACES],
            pipelines: [None; MAX_PIPELINES],
            command_buffers: [const { None }; MAX_COMMAND_BUFFERS],
            submissions: [None; MAX_COMMAND_BUFFERS],
            fences: FencePool::new(),
            next_handle: 1,
            faults: [Aegis3dFault::default(); MAX_FAULTS],
            fault_count: 0,
            fault_head: 0,
            rejected_commands: 0,
            submissions_total: 0,
        })
    }

    pub fn software(config: MemoryConfig) -> Result<Self, StatusCode> {
        Self::new(config, BackendStatus::software(Capabilities::software()))
    }

    pub const fn backend(&self) -> BackendStatus {
        self.backend
    }

    pub const fn capabilities(&self) -> Capabilities {
        self.backend.capabilities
    }

    pub fn device_info(&self) -> Aegis3dDeviceInfo {
        Aegis3dDeviceInfo::from_capabilities(self.backend.capabilities, self.backend.kind as u16)
    }

    fn allocate_handle(&mut self) -> Result<u32, StatusCode> {
        for _ in 0..u32::MAX {
            let id = self.next_handle;
            self.next_handle = self.next_handle.wrapping_add(1).max(1);
            if id == 0 {
                continue;
            }
            let used = self.contexts.iter().flatten().any(|c| c.id.0 == id)
                || self.surfaces.iter().flatten().any(|s| s.id.0 == id)
                || self.pipelines.iter().flatten().any(|p| p.id.0 == id);
            if !used {
                return Ok(id);
            }
        }
        Err(StatusCode::OutOfMemory)
    }

    fn context(&self, owner: ContextId) -> Result<Context, StatusCode> {
        self.contexts
            .iter()
            .flatten()
            .find(|c| c.id == owner)
            .copied()
            .ok_or(StatusCode::InvalidHandle)
    }

    fn context_mut(&mut self, owner: ContextId) -> Result<&mut Context, StatusCode> {
        self.contexts
            .iter_mut()
            .flatten()
            .find(|c| c.id == owner)
            .ok_or(StatusCode::InvalidHandle)
    }

    fn require_active(&self, owner: ContextId) -> Result<Context, StatusCode> {
        let context = self.context(owner)?;
        if context.state != ContextState::Active {
            return Err(StatusCode::InvalidState);
        }
        Ok(context)
    }

    pub fn create_context(
        &mut self,
        pid: u32,
        uid: u32,
        requested_features: u64,
        quota_bytes: u64,
        tick: u64,
    ) -> Result<ContextId, StatusCode> {
        if pid == 0 || quota_bytes == 0 || requested_features == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        if requested_features & !self.backend.capabilities.features != 0 {
            return Err(StatusCode::Unsupported);
        }
        let slot = self
            .contexts
            .iter()
            .position(|c| c.is_none())
            .ok_or(StatusCode::OutOfMemory)?;
        let id = Handle(self.allocate_handle()?);
        let quota = quota_bytes.min(self.memory.config().max_owner_bytes);
        self.contexts[slot] = Some(Context::new(id, pid, uid, requested_features, quota, tick));
        Ok(id)
    }

    /// Tear down a context and every resource that names it.  Queues must be
    /// idle or lost first; a live submitted fence causes `Busy`.  When DMA
    /// backings are still attached the context is left intact with `Busy`:
    /// the trusted adapter owns those pages, so they must be collected with
    /// [`Self::destroy_context_collecting`] instead of being dropped here.
    pub fn destroy_context(&mut self, owner: ContextId) -> Result<u32, StatusCode> {
        self.context(owner)?;
        if self.submissions.iter().flatten().any(|s| s.owner == owner) {
            return Err(StatusCode::Busy);
        }
        if self.memory.owner_backing_count(owner) != 0 {
            return Err(StatusCode::Busy);
        }
        let mut released = self.memory.release_owner(owner);
        for surface in &mut self.surfaces {
            if surface.is_some_and(|s| s.owner == owner) {
                *surface = None;
                released += 1;
            }
        }
        for pipeline in &mut self.pipelines {
            if pipeline.is_some_and(|p| p.owner == owner) {
                *pipeline = None;
                released += 1;
            }
        }
        for index in 0..MAX_COMMAND_BUFFERS {
            if self.command_buffers[index]
                .as_ref()
                .is_some_and(|c| c.owner() == owner)
            {
                self.command_buffers[index] = None;
                self.submissions[index] = None;
                released += 1;
            }
        }
        released = released.saturating_add(self.fences.release_owner(owner));
        if let Some(slot) = self
            .contexts
            .iter()
            .position(|c| c.is_some_and(|c| c.id == owner))
        {
            self.contexts[slot] = None;
        }
        Ok(released)
    }

    /// Destroy a context while returning every DMA backing to the caller,
    /// which owns and must free the physical pages.
    pub fn destroy_context_collecting(
        &mut self,
        owner: ContextId,
        backings: &mut [Backing],
    ) -> Result<(u32, usize), StatusCode> {
        self.context(owner)?;
        if self.submissions.iter().flatten().any(|s| s.owner == owner) {
            return Err(StatusCode::Busy);
        }
        let collected = self.memory.collect_owner_backings(owner, backings)?;
        let released = self.destroy_context(owner)?;
        Ok((released, collected))
    }

    pub fn allocate_buffer(
        &mut self,
        owner: ContextId,
        desc: BufferDesc,
    ) -> Result<BufferId, StatusCode> {
        let context = self.require_active(owner)?;
        if self.backend.capabilities.max_buffer_bytes != 0
            && desc.size > self.backend.capabilities.max_buffer_bytes
        {
            return Err(StatusCode::OutOfRange);
        }
        if self
            .memory
            .owner_bytes(owner)
            .checked_add(desc.size)
            .is_none_or(|v| v > context.quota_bytes)
        {
            return Err(StatusCode::QuotaExceeded);
        }
        let id = self.memory.allocate(owner, desc)?;
        if let Ok(context) = self.context_mut(owner) {
            context.buffers = context.buffers.saturating_add(1);
        }
        Ok(id)
    }

    pub fn free_buffer(&mut self, owner: ContextId, id: BufferId) -> Result<(), StatusCode> {
        self.require_active(owner)?;
        self.memory.free(owner, id)?;
        if let Ok(context) = self.context_mut(owner) {
            context.buffers = context.buffers.saturating_sub(1);
        }
        Ok(())
    }

    /// Free a buffer and hand its DMA backing back to the trusted adapter.
    pub fn free_buffer_with_backing(
        &mut self,
        owner: ContextId,
        id: BufferId,
    ) -> Result<Option<Backing>, StatusCode> {
        self.require_active(owner)?;
        let backing = match self.memory.take_backing(owner, id) {
            Ok(backing) => Some(backing),
            Err(StatusCode::NotMapped) => None,
            Err(error) => return Err(error),
        };
        self.memory.free(owner, id)?;
        if let Ok(context) = self.context_mut(owner) {
            context.buffers = context.buffers.saturating_sub(1);
        }
        Ok(backing)
    }

    pub fn bind_buffer_backing(
        &mut self,
        owner: ContextId,
        id: BufferId,
        backing: crate::memory::Backing,
    ) -> Result<(), StatusCode> {
        self.require_active(owner)?;
        self.memory.bind_backing(owner, id, backing)
    }

    pub fn map_buffer(
        &mut self,
        owner: ContextId,
        id: BufferId,
    ) -> Result<crate::memory::Backing, StatusCode> {
        self.require_active(owner)?;
        self.memory.map(owner, id)
    }

    pub fn unmap_buffer(&mut self, owner: ContextId, id: BufferId) -> Result<(), StatusCode> {
        self.require_active(owner)?;
        self.memory.unmap(owner, id)
    }

    pub fn create_surface(
        &mut self,
        owner: ContextId,
        buffer: BufferId,
        width: u32,
        height: u32,
        stride: u32,
        format: crate::abi::PixelFormat,
    ) -> Result<SurfaceId, StatusCode> {
        self.require_active(owner)?;
        let object = self.memory.get(owner, buffer)?;
        if object.usage & crate::memory::usage::RENDER_TARGET == 0 {
            return Err(StatusCode::PermissionDenied);
        }
        if width == 0 || height == 0 || format == crate::abi::PixelFormat::Invalid {
            return Err(StatusCode::InvalidArgument);
        }
        let slot = self
            .surfaces
            .iter()
            .position(|s| s.is_none())
            .ok_or(StatusCode::OutOfMemory)?;
        let id = Handle(self.allocate_handle()?);
        let surface = Surface {
            id,
            owner,
            buffer,
            width,
            height,
            stride,
            format,
            presented: 0,
            state: SurfaceState::Ready,
        };
        surface.validate()?;
        if surface.bytes().is_none_or(|bytes| bytes > object.size) {
            return Err(StatusCode::OutOfRange);
        }
        self.surfaces[slot] = Some(surface);
        Ok(id)
    }

    pub fn present_surface(&mut self, owner: ContextId, id: SurfaceId) -> Result<(), StatusCode> {
        self.require_active(owner)?;
        let surface = self
            .surfaces
            .iter_mut()
            .flatten()
            .find(|s| s.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if surface.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        surface.validate()?;
        if surface.state != SurfaceState::Ready {
            return Err(StatusCode::InvalidState);
        }
        surface.presented = surface.presented.saturating_add(1);
        Ok(())
    }

    pub fn create_pipeline(
        &mut self,
        owner: ContextId,
        stages: u32,
        features: u64,
        shader_checksum: u64,
    ) -> Result<PipelineId, StatusCode> {
        let context = self.require_active(owner)?;
        if stages == 0
            || stages & !(stage::DRAW | stage::COMPUTE) != 0
            || features & !self.backend.capabilities.features != 0
        {
            return Err(StatusCode::Unsupported);
        }
        if stages & stage::COMPUTE != 0
            && !self.backend.capabilities.supports(feature::COMPUTE_SHADER)
        {
            return Err(StatusCode::Unsupported);
        }
        if stages & stage::FRAGMENT != 0
            && !self.backend.capabilities.supports(feature::FRAGMENT_SHADER)
        {
            return Err(StatusCode::Unsupported);
        }
        if stages & stage::VERTEX != 0
            && !self.backend.capabilities.supports(feature::VERTEX_SHADER)
        {
            return Err(StatusCode::Unsupported);
        }
        let slot = self
            .pipelines
            .iter()
            .position(|p| p.is_none())
            .ok_or(StatusCode::OutOfMemory)?;
        let id = Handle(self.allocate_handle()?);
        let pipeline = Pipeline {
            id,
            owner,
            stages,
            features,
            shader_checksum,
            state: PipelineState::Ready,
        };
        pipeline.validate_in(&context)?;
        self.pipelines[slot] = Some(pipeline);
        Ok(id)
    }

    pub fn create_command_buffer(&mut self, owner: ContextId) -> Result<u32, StatusCode> {
        self.require_active(owner)?;
        let slot = self
            .command_buffers
            .iter()
            .position(|c| c.is_none())
            .ok_or(StatusCode::OutOfMemory)?;
        self.command_buffers[slot] = Some(Box::new(CommandBuffer::new(owner)));
        if let Ok(context) = self.context_mut(owner) {
            context.command_buffers = context.command_buffers.saturating_add(1);
        }
        Ok(slot as u32)
    }

    pub fn push_command(
        &mut self,
        owner: ContextId,
        command_buffer: u32,
        command: Command,
    ) -> Result<(), StatusCode> {
        self.require_active(owner)?;
        let slot = command_buffer as usize;
        let cb = self
            .command_buffers
            .get_mut(slot)
            .and_then(|c| c.as_mut())
            .ok_or(StatusCode::InvalidHandle)?;
        cb.push(owner, command)
    }

    pub fn validate_command_buffer(
        &mut self,
        owner: ContextId,
        command_buffer: u32,
    ) -> Result<BatchSummary, StatusCode> {
        self.require_active(owner)?;
        let slot = command_buffer as usize;
        if slot >= MAX_COMMAND_BUFFERS {
            return Err(StatusCode::InvalidHandle);
        }
        let mut cb = self.command_buffers[slot]
            .take()
            .ok_or(StatusCode::InvalidHandle)?;
        let mut validator = ServiceValidator {
            memory: &mut self.memory,
            surfaces: &self.surfaces,
            pipelines: &self.pipelines,
            max_vertex_count: 1 << 20,
        };
        let result = cb.validate(owner, &mut validator);
        self.command_buffers[slot] = Some(cb);
        if result.is_err() {
            self.rejected_commands = self.rejected_commands.saturating_add(1);
        }
        result
    }

    pub fn submit(
        &mut self,
        owner: ContextId,
        command_buffer: u32,
        tick: u64,
        timeout_ticks: u64,
    ) -> Result<FenceId, StatusCode> {
        self.require_active(owner)?;
        let slot = command_buffer as usize;
        if slot >= MAX_COMMAND_BUFFERS {
            return Err(StatusCode::InvalidHandle);
        }
        let state = self.command_buffers[slot]
            .as_ref()
            .ok_or(StatusCode::InvalidHandle)?
            .state();
        if state != BufferState::Validated {
            return Err(StatusCode::InvalidState);
        }
        if self.submissions[slot].is_some() {
            return Err(StatusCode::Busy);
        }
        let fence = self.fences.submit(owner, tick, timeout_ticks)?;
        self.command_buffers[slot]
            .as_mut()
            .ok_or(StatusCode::InvalidHandle)?
            .mark_submitted(owner)?;
        self.submissions[slot] = Some(Submission {
            fence,
            command_buffer: slot as u32,
            owner,
        });
        self.submissions_total = self.submissions_total.saturating_add(1);
        if let Ok(context) = self.context_mut(owner) {
            context.submissions = context.submissions.saturating_add(1);
        }
        Ok(Handle(fence))
    }

    pub fn validate_buffer_access(
        &mut self,
        owner: ContextId,
        id: BufferId,
        offset: u64,
        length: u64,
        write: bool,
    ) -> Result<(), StatusCode> {
        self.require_active(owner)?;
        self.memory
            .validate_access(owner, id, offset, length, write)
    }

    /// Terminate every graphics context owned by a process and return its
    /// DMA backings for the kernel adapter to release.
    pub fn release_process(
        &mut self,
        pid: u32,
        tick: u64,
        backings: &mut [Backing],
    ) -> Result<(u32, usize), StatusCode> {
        if pid == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        let mut contexts = 0;
        let mut collected = 0;
        while let Some(owner) = self
            .contexts
            .iter()
            .flatten()
            .find(|c| c.pid == pid)
            .map(|c| c.id)
        {
            if self.submissions.iter().flatten().any(|s| s.owner == owner) {
                let _ = self.recover_context(owner, tick);
            }
            let (_, count) = self.destroy_context_collecting(owner, &mut backings[collected..])?;
            collected += count;
            contexts += 1;
        }
        Ok((contexts, collected))
    }

    /// Execute a submitted batch on the CPU reference backend.  This is a
    /// real triangle pipeline with vertex-color interpolation and depth; it is
    /// only used when the backend level is `SoftwareRaster`.
    pub fn execute_software(
        &mut self,
        owner: ContextId,
        command_buffer: u32,
    ) -> Result<SoftwareDrawStats, StatusCode> {
        if !self.backend.capabilities.supports(feature::SOFTWARE_RASTER)
            && self.backend.level != AccelerationLevel::SoftwareRaster
        {
            return Err(StatusCode::Unsupported);
        }
        let slot = command_buffer as usize;
        if slot >= MAX_COMMAND_BUFFERS {
            return Err(StatusCode::InvalidHandle);
        }
        let mut cb = self.command_buffers[slot]
            .take()
            .ok_or(StatusCode::InvalidHandle)?;
        if cb.owner() != owner {
            self.command_buffers[slot] = Some(cb);
            return Err(StatusCode::PermissionDenied);
        }
        if cb.state() != BufferState::Submitted {
            self.command_buffers[slot] = Some(cb);
            return Err(StatusCode::InvalidState);
        }

        let mut stats = SoftwareDrawStats::default();
        let mut pipeline: Option<Pipeline> = None;
        let result = (|| -> Result<(), StatusCode> {
            for command in cb.commands() {
                let op = command.opcode().ok_or(StatusCode::CorruptCommand)?;
                match op {
                    crate::command::CommandOp::Nop
                    | crate::command::CommandOp::BindVertexBuffer
                    | crate::command::CommandOp::BindIndexBuffer
                    | crate::command::CommandOp::BindUniformBuffer
                    | crate::command::CommandOp::BindTexture
                    | crate::command::CommandOp::Signal => {}
                    crate::command::CommandOp::SetPipeline => {
                        let id = Handle(command.resource);
                        let found = self
                            .pipelines
                            .iter()
                            .flatten()
                            .find(|p| p.id == id)
                            .copied()
                            .ok_or(StatusCode::InvalidHandle)?;
                        if found.owner != owner {
                            return Err(StatusCode::PermissionDenied);
                        }
                        found.validate()?;
                        pipeline = Some(found);
                    }
                    crate::command::CommandOp::Draw => {
                        let active = pipeline.ok_or(StatusCode::InvalidState)?;
                        let surface_id = Handle(command.aux);
                        let surface = self
                            .surfaces
                            .iter()
                            .flatten()
                            .find(|s| s.id == surface_id)
                            .copied()
                            .ok_or(StatusCode::InvalidHandle)?;
                        if surface.owner != owner {
                            return Err(StatusCode::PermissionDenied);
                        }
                        surface.validate()?;
                        if surface.state != SurfaceState::Ready {
                            return Err(StatusCode::InvalidState);
                        }
                        if command.a == 0
                            || command.a > SOFTWARE_MAX_VERTICES
                            || command.d as u64 != SOFTWARE_VERTEX_STRIDE
                            || command.length != (command.a as u64) * SOFTWARE_VERTEX_STRIDE
                            || !command
                                .offset
                                .is_multiple_of(core::mem::align_of::<RasterVertex>() as u64)
                        {
                            return Err(StatusCode::InvalidArgument);
                        }
                        let vertex_buffer = Handle(command.resource);
                        if vertex_buffer == surface.buffer {
                            // The rasterizer must not hold aliased read/write
                            // views of the same DMA allocation.
                            return Err(StatusCode::InvalidArgument);
                        }
                        if surface.format.bytes_per_pixel() != 4
                            || !surface.stride.is_multiple_of(4)
                        {
                            return Err(StatusCode::InvalidArgument);
                        }
                        let pixel_stride = surface.stride / 4;
                        let target_bytes = (surface.stride as u64)
                            .checked_mul(surface.height as u64)
                            .ok_or(StatusCode::OutOfRange)?;
                        if (surface.width as u64) * (surface.height as u64) > SOFTWARE_MAX_PIXELS {
                            return Err(StatusCode::OutOfRange);
                        }
                        self.memory.validate_access(
                            owner,
                            vertex_buffer,
                            command.offset,
                            command.length,
                            false,
                        )?;
                        self.memory.validate_access(
                            owner,
                            surface.buffer,
                            0,
                            target_bytes,
                            true,
                        )?;
                        let vertex_backing = self
                            .memory
                            .get(owner, vertex_buffer)?
                            .backing
                            .ok_or(StatusCode::NotMapped)?;
                        let target_backing = self
                            .memory
                            .get(owner, surface.buffer)?
                            .backing
                            .ok_or(StatusCode::NotMapped)?;
                        if vertex_backing.bytes < command.offset.saturating_add(command.length)
                            || target_backing.bytes < target_bytes
                        {
                            return Err(StatusCode::OutOfRange);
                        }
                        let vertex_address = vertex_backing
                            .cpu_addr
                            .checked_add(command.offset)
                            .ok_or(StatusCode::OutOfRange)?;
                        // Distinct BufferIds are not enough: the two backings
                        // must also cover disjoint memory or the immutable
                        // vertex slice and the mutable pixel slice would
                        // alias.
                        let vertex_view = Backing {
                            cpu_addr: vertex_address,
                            dma_addr: vertex_backing
                                .dma_addr
                                .checked_add(command.offset)
                                .ok_or(StatusCode::OutOfRange)?,
                            bytes: command.length,
                        };
                        let target_view = Backing {
                            cpu_addr: target_backing.cpu_addr,
                            dma_addr: target_backing.dma_addr,
                            bytes: target_bytes,
                        };
                        if vertex_view.overlaps(&target_view) {
                            return Err(StatusCode::InvalidArgument);
                        }
                        // SAFETY: the memory manager validated the owner and
                        // the complete range; the backing is kernel-owned DMA
                        // memory; RasterVertex is repr(C) and contains only
                        // i32 fields, so every bit pattern is valid, and the
                        // offset is aligned for RasterVertex.
                        let vertices = unsafe {
                            core::slice::from_raw_parts(
                                vertex_address as *const RasterVertex,
                                command.a as usize,
                            )
                        };
                        // SAFETY: the target backing is disjoint from the
                        // vertex range, the range is validated writable and
                        // covers byte_stride*height bytes, i.e.
                        // pixel_stride*height u32 pixels.
                        let pixels = unsafe {
                            core::slice::from_raw_parts_mut(
                                target_backing.cpu_addr as *mut u32,
                                (pixel_stride as usize) * (surface.height as usize),
                            )
                        };
                        let depth_pixels = (surface.width as usize) * (surface.height as usize);
                        let mut depth: Vec<u32> = Vec::new();
                        depth
                            .try_reserve_exact(depth_pixels)
                            .map_err(|_| StatusCode::OutOfMemory)?;
                        depth.resize(depth_pixels, u32::MAX);
                        let mut target = SoftwareTarget::new(
                            pixels,
                            &mut depth,
                            surface.width,
                            surface.height,
                            pixel_stride,
                        )
                        .map_err(|_| StatusCode::InvalidArgument)?;

                        let shader = if active.features & feature::SDF_ROUNDED_RECT != 0 {
                            // Compile once per draw, not once per pixel.
                            crate::shader::optimize(&library::rounded_rect()).ok()
                        } else {
                            None
                        };
                        let mut draw_stats = DrawStats::default();
                        let (triangles, _) = vertices.as_chunks::<3>();
                        for triangle in triangles {
                            raster::draw_triangle(
                                &mut target,
                                triangle[0],
                                triangle[1],
                                triangle[2],
                                shader.as_ref(),
                                None,
                                BlendMode::Opaque,
                                &mut draw_stats,
                            )
                            .map_err(|_| StatusCode::InvalidArgument)?;
                        }
                        stats.draws = stats.draws.saturating_add(1);
                        stats.triangles = stats.triangles.saturating_add(draw_stats.triangles);
                        stats.pixels = stats.pixels.saturating_add(draw_stats.pixels);
                    }
                    crate::command::CommandOp::Present => {
                        let surface_id = Handle(command.resource);
                        let surface = self
                            .surfaces
                            .iter_mut()
                            .flatten()
                            .find(|s| s.id == surface_id)
                            .ok_or(StatusCode::InvalidHandle)?;
                        if surface.owner != owner {
                            return Err(StatusCode::PermissionDenied);
                        }
                        surface.presented = surface.presented.saturating_add(1);
                        surface.state = SurfaceState::Ready;
                    }
                    _ => return Err(StatusCode::Unsupported),
                }
            }
            Ok(())
        })();

        match result {
            Ok(()) => {
                // The batch has run to completion on this backend; advance the
                // command buffer so it can never be executed or presented a
                // second time.  Fence completion stays with `complete`.
                let marked = cb.mark_completed(owner);
                self.command_buffers[slot] = Some(cb);
                marked?;
                Ok(stats)
            }
            Err(error) => {
                let _ = cb.mark_failed(owner);
                self.command_buffers[slot] = Some(cb);
                Err(error)
            }
        }
    }

    /* -----------------------------------------------------------------
     * Virgl backend execution
     * ----------------------------------------------------------------- */

    /// Execute a submitted batch through a host Virgl backend.
    ///
    /// The service keeps ownership and validation authority: the sink only
    /// receives buffers whose owner and range the memory manager already
    /// validated, and it never sees raw Ring-3 pointers.  Draw commands are
    /// translated to a Virgl command stream by the Aegis3D encoder; the sink
    /// maps buffers to host resources and submits the stream.
    pub fn execute_virgl(
        &mut self,
        owner: ContextId,
        command_buffer: u32,
        sink: &mut impl VirglSink,
    ) -> Result<VirglStats, StatusCode> {
        if !self.backend.capabilities.supports(feature::VIRTIO_VIRGL) {
            return Err(StatusCode::Unsupported);
        }
        let slot = command_buffer as usize;
        if slot >= MAX_COMMAND_BUFFERS {
            return Err(StatusCode::InvalidHandle);
        }
        let mut cb = self.command_buffers[slot]
            .take()
            .ok_or(StatusCode::InvalidHandle)?;
        if cb.owner() != owner {
            self.command_buffers[slot] = Some(cb);
            return Err(StatusCode::PermissionDenied);
        }
        if cb.state() != BufferState::Submitted {
            self.command_buffers[slot] = Some(cb);
            return Err(StatusCode::InvalidState);
        }

        let mut stats = VirglStats::default();
        let mut pipeline: Option<Pipeline> = None;
        let result = (|| -> Result<(), StatusCode> {
            for command in cb.commands() {
                let op = command.opcode().ok_or(StatusCode::CorruptCommand)?;
                match op {
                    crate::command::CommandOp::Nop
                    | crate::command::CommandOp::BindVertexBuffer
                    | crate::command::CommandOp::BindIndexBuffer
                    | crate::command::CommandOp::BindUniformBuffer
                    | crate::command::CommandOp::BindTexture
                    | crate::command::CommandOp::Signal => {}
                    crate::command::CommandOp::SetPipeline => {
                        let id = Handle(command.resource);
                        let found = self
                            .pipelines
                            .iter()
                            .flatten()
                            .find(|p| p.id == id)
                            .copied()
                            .ok_or(StatusCode::InvalidHandle)?;
                        if found.owner != owner {
                            return Err(StatusCode::PermissionDenied);
                        }
                        found.validate()?;
                        pipeline = Some(found);
                    }
                    crate::command::CommandOp::Draw => {
                        let active = pipeline.ok_or(StatusCode::InvalidState)?;
                        let surface_id = Handle(command.aux);
                        let surface = self
                            .surfaces
                            .iter()
                            .flatten()
                            .find(|s| s.id == surface_id)
                            .copied()
                            .ok_or(StatusCode::InvalidHandle)?;
                        if surface.owner != owner {
                            return Err(StatusCode::PermissionDenied);
                        }
                        surface.validate()?;
                        if surface.state != SurfaceState::Ready {
                            return Err(StatusCode::InvalidState);
                        }
                        if command.a == 0
                            || command.d as u64 != SOFTWARE_VERTEX_STRIDE
                            || command.length != (command.a as u64) * SOFTWARE_VERTEX_STRIDE
                            || command.offset > u32::MAX as u64
                            || command.offset % 4 != 0
                        {
                            return Err(StatusCode::InvalidArgument);
                        }
                        let vertex_buffer = Handle(command.resource);
                        if vertex_buffer == surface.buffer {
                            return Err(StatusCode::InvalidArgument);
                        }
                        let target_bytes = (surface.stride as u64)
                            .checked_mul(surface.height as u64)
                            .ok_or(StatusCode::OutOfRange)?;
                        self.memory.validate_access(
                            owner,
                            vertex_buffer,
                            command.offset,
                            command.length,
                            false,
                        )?;
                        self.memory.validate_access(
                            owner,
                            surface.buffer,
                            0,
                            target_bytes,
                            true,
                        )?;
                        let vertex_object = self.memory.get(owner, vertex_buffer)?;
                        let target_object = self.memory.get(owner, surface.buffer)?;
                        let vertex_backing = vertex_object.backing.ok_or(StatusCode::NotMapped)?;
                        let target_backing = target_object.backing.ok_or(StatusCode::NotMapped)?;
                        if vertex_backing.bytes < command.offset.saturating_add(command.length)
                            || target_backing.bytes < target_bytes
                        {
                            return Err(StatusCode::OutOfRange);
                        }
                        let vertex_view = Backing {
                            cpu_addr: vertex_backing
                                .cpu_addr
                                .checked_add(command.offset)
                                .ok_or(StatusCode::OutOfRange)?,
                            dma_addr: vertex_backing
                                .dma_addr
                                .checked_add(command.offset)
                                .ok_or(StatusCode::OutOfRange)?,
                            bytes: command.length,
                        };
                        let target_view = Backing {
                            cpu_addr: target_backing.cpu_addr,
                            dma_addr: target_backing.dma_addr,
                            bytes: target_bytes,
                        };
                        if vertex_view.overlaps(&target_view) {
                            return Err(StatusCode::InvalidArgument);
                        }
                        let vertex_resource = sink.resource(
                            owner,
                            VirglBufferView {
                                id: vertex_buffer,
                                backing: vertex_backing,
                                size: vertex_object.size,
                                usage: vertex_object.usage,
                                width: 0,
                                height: 0,
                                stride: 0,
                                format: crate::abi::PixelFormat::Invalid,
                            },
                        )?;
                        let target_resource = sink.resource(
                            owner,
                            VirglBufferView {
                                id: surface.buffer,
                                backing: target_backing,
                                size: target_object.size,
                                usage: target_object.usage,
                                width: surface.width,
                                height: surface.height,
                                stride: surface.stride,
                                format: surface.format,
                            },
                        )?;

                        let vertex_shader =
                            crate::tgsi::default_vertex().map_err(|_| StatusCode::BackendUnavailable)?;
                        let fragment = fragment_for(&active)?;
                        let fragment_shader =
                            crate::tgsi::lower(&fragment).map_err(|_| StatusCode::BackendUnavailable)?;

                        let target_format = virgl_format(surface.format)?;
                        let mut stream = crate::virgl::CommandStream::new();
                        let mut handles = crate::virgl::HandleAllocator::new();
                        crate::virgl::encode_triangle_batch(
                            &mut stream,
                            &mut handles,
                            &crate::virgl::TriangleBatch {
                                target_resource,
                                target_format,
                                width: surface.width,
                                height: surface.height,
                                vertex_resource,
                                vertex_stride: command.d,
                                vertex_offset: command.offset as u32,
                                vertex_count: command.a,
                                vertex_format: crate::virgl::pipe::format::R32G32B32A32_SINT,
                                vertex_shader: vertex_shader.bytes(),
                                fragment_shader: fragment_shader.bytes(),
                                clear_color: None,
                                sampler: None,
                            },
                        )
                        .map_err(|_| StatusCode::OutOfRange)?;
                        sink.submit(owner, stream.words(), &[surface.buffer])?;
                        stats.draws = stats.draws.saturating_add(1);
                        stats.submitted_dwords =
                            stats.submitted_dwords.saturating_add(stream.len() as u64);
                    }
                    crate::command::CommandOp::Present => {
                        let surface_id = Handle(command.resource);
                        let surface = self
                            .surfaces
                            .iter_mut()
                            .flatten()
                            .find(|s| s.id == surface_id)
                            .ok_or(StatusCode::InvalidHandle)?;
                        if surface.owner != owner {
                            return Err(StatusCode::PermissionDenied);
                        }
                        surface.presented = surface.presented.saturating_add(1);
                        surface.state = SurfaceState::Ready;
                    }
                    _ => return Err(StatusCode::Unsupported),
                }
            }
            Ok(())
        })();

        match result {
            Ok(()) => {
                // The batch has run to completion on this backend; advance the
                // command buffer so it can never be executed or presented a
                // second time.  Fence completion stays with `complete`.
                let marked = cb.mark_completed(owner);
                self.command_buffers[slot] = Some(cb);
                marked?;
                Ok(stats)
            }
            Err(error) => {
                let _ = cb.mark_failed(owner);
                self.command_buffers[slot] = Some(cb);
                Err(error)
            }
        }
    }

    pub fn complete(
        &mut self,
        owner: ContextId,
        fence: FenceId,
        tick: u64,
    ) -> Result<(), StatusCode> {
        self.fences.complete(owner, fence.0, tick)?;
        let mut outcome = Ok(());
        if let Some(index) = self
            .submissions
            .iter()
            .position(|s| s.is_some_and(|s| s.fence == fence.0 && s.owner == owner))
        {
            // Always finalize the submission entry, even when the command
            // buffer rejects the transition: leaving it live would strand the
            // slot forever.
            if let Some(submission) = self.submissions[index] {
                if let Some(cb) = self
                    .command_buffers
                    .get_mut(submission.command_buffer as usize)
                    .and_then(|c| c.as_mut())
                {
                    outcome = match cb.state() {
                        BufferState::Submitted => cb.mark_completed(owner),
                        // Execution already completed the batch.
                        BufferState::Completed => Ok(()),
                        _ => Err(StatusCode::InvalidState),
                    };
                }
            }
            self.submissions[index] = None;
            if let Ok(context) = self.context_mut(owner) {
                context.completed = context.completed.saturating_add(1);
            }
        }
        outcome
    }

    pub fn poll(
        &mut self,
        owner: ContextId,
        fence: FenceId,
        tick: u64,
    ) -> Result<FenceState, StatusCode> {
        let previous = self.fences.get(owner, fence.0)?.state;
        let state = self.fences.poll(owner, fence.0, tick)?;
        // Only the Pending -> TimedOut transition faults the batch; polling an
        // already timed-out fence must not append a new fault every time.
        if state == FenceState::TimedOut && previous == FenceState::Pending {
            self.fail_fence(owner, fence.0);
        }
        Ok(state)
    }

    fn fail_fence(&mut self, owner: ContextId, fence: u32) {
        let mut context = owner;
        let mut resource = 0;
        if let Some(index) = self
            .submissions
            .iter()
            .position(|s| s.is_some_and(|s| s.fence == fence && s.owner == owner))
        {
            let submission = self.submissions[index].unwrap();
            context = submission.owner;
            resource = self
                .command_buffers
                .get(index)
                .and_then(|c| c.as_ref())
                .map(|c| c.summary().commands)
                .unwrap_or(0);
            if let Some(cb) = self.command_buffers[index].as_mut() {
                let _ = cb.mark_failed(owner);
            }
            self.submissions[index] = None;
        }
        self.record_fault(Aegis3dFault {
            code: 8,
            context: context.0,
            resource,
            address: 0,
            sequence: fence as u64,
            ticks: 0,
        });
    }

    pub fn recover_context(&mut self, owner: ContextId, tick: u64) -> Result<u32, StatusCode> {
        let context = self.context(owner)?;
        if context.state == ContextState::Closed {
            return Err(StatusCode::InvalidState);
        }
        let mut failed = 0;
        for index in 0..MAX_COMMAND_BUFFERS {
            if self.submissions[index].is_some_and(|s| s.owner == owner) {
                let submission = self.submissions[index].unwrap();
                let _ = self.fences.fault(owner, submission.fence);
                if let Some(cb) = self.command_buffers[index].as_mut() {
                    let _ = cb.mark_failed(owner);
                }
                self.submissions[index] = None;
                failed += 1;
            }
        }
        if let Ok(context) = self.context_mut(owner) {
            context.state = ContextState::Active;
        }
        self.record_fault(Aegis3dFault {
            code: 9,
            context: owner.0,
            resource: failed,
            address: 0,
            sequence: self.fault_count,
            ticks: tick,
        });
        Ok(failed)
    }

    pub fn release_fence(&mut self, owner: ContextId, fence: FenceId) -> Result<(), StatusCode> {
        self.fences.release(owner, fence.0)
    }

    pub fn memory_stats(&self) -> MemoryStats {
        self.memory.stats()
    }

    pub fn stats(&self) -> Aegis3dStats {
        let memory = self.memory.stats();
        Aegis3dStats {
            buffers: memory.buffers,
            bytes_allocated: memory.bytes_allocated,
            peak_bytes: memory.peak_bytes,
            gpu_va_used: memory.gpu_va_used,
            submissions: self.submissions_total,
            completed: self.fences.completed(),
            timed_out: self.fences.timed_out(),
            rejected: self.rejected_commands,
            contexts: self.contexts.iter().flatten().count() as u32,
            active_backend: self.backend.kind as u32,
            hardware_accelerated: u32::from(self.backend.hardware_accelerated()),
            reserved: 0,
        }
    }

    pub fn faults(&self) -> &[Aegis3dFault] {
        &self.faults[..]
    }

    pub const fn fault_count(&self) -> u64 {
        self.fault_count
    }

    fn record_fault(&mut self, fault: Aegis3dFault) {
        self.faults[self.fault_head] = fault;
        self.fault_head = (self.fault_head + 1) % MAX_FAULTS;
        self.fault_count = self.fault_count.saturating_add(1);
    }

    pub fn backend_available(&self) -> bool {
        self.backend.initialized
    }
}

/// Fragment program for a pipeline: the rounded-rect SDF composite when the
/// pipeline requested it, otherwise the interpolated vertex color.
fn fragment_for(pipeline: &Pipeline) -> Result<crate::shader::ShaderProgram, StatusCode> {
    use crate::shader::{
        Fixed, Instruction, ShaderOp, ShaderProgram, ShaderStage, Source, Vec4, HALF, ONE,
    };
    if pipeline.features & feature::SDF_ROUNDED_RECT == 0 {
        return Ok(library::solid_color(ShaderStage::Fragment));
    }
    let mut program = ShaderProgram::new(ShaderStage::Fragment);
    program
        .add_input(crate::shader::InputKind::Color, 4)
        .map_err(|_| StatusCode::InvalidArgument)?;
    program
        .add_input(crate::shader::InputKind::Uv, 4)
        .map_err(|_| StatusCode::InvalidArgument)?;
    program
        .push(Instruction::new(
            ShaderOp::SdfRoundRect,
            1,
            Source::Input(1),
            Source::Constant(Vec4::new(ONE / 2, ONE / 2, 0, 0)),
            Source::Constant(Vec4::new(ONE / 8, 0, 0, 0)),
        ))
        .map_err(|_| StatusCode::InvalidArgument)?;
    // coverage = clamp(0.5 - distance, 0, 1)
    program
        .push(Instruction::new(
            ShaderOp::Sub,
            2,
            Source::Constant(Vec4::splat(Fixed(HALF))),
            Source::Register(1),
            Source::Constant(Vec4::ZERO),
        ))
        .map_err(|_| StatusCode::InvalidArgument)?;
    program
        .push(Instruction::new(
            ShaderOp::Min,
            3,
            Source::Register(2),
            Source::Constant(Vec4::splat(Fixed::ONE)),
            Source::Constant(Vec4::ZERO),
        ))
        .map_err(|_| StatusCode::InvalidArgument)?;
    program
        .push(Instruction::new(
            ShaderOp::Max,
            4,
            Source::Register(3),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ))
        .map_err(|_| StatusCode::InvalidArgument)?;
    program
        .push(Instruction::new(
            ShaderOp::Mul,
            5,
            Source::Register(4),
            Source::Input(0),
            Source::Constant(Vec4::ZERO),
        ))
        .map_err(|_| StatusCode::InvalidArgument)?;
    program.set_output(5);
    Ok(program)
}

/// Translate an Aegis3D pixel format to its Virgl/Gallium equivalent.
fn virgl_format(format: crate::abi::PixelFormat) -> Result<u32, StatusCode> {
    use crate::abi::PixelFormat;
    use crate::virgl::pipe::format as virgl;
    Ok(match format {
        PixelFormat::Rgba8Unorm => virgl::R8G8B8A8_UNORM,
        PixelFormat::Bgra8Unorm => virgl::B8G8R8A8_UNORM,
        PixelFormat::R8Unorm => virgl::R8_UNORM,
        PixelFormat::Rg8Unorm => virgl::R8G8_UNORM,
        PixelFormat::Depth32Float => virgl::R32_FLOAT,
        PixelFormat::Invalid => return Err(StatusCode::InvalidArgument),
    })
}

struct ServiceValidator<'a> {
    memory: &'a mut GpuMemoryManager,
    surfaces: &'a [Option<Surface>; MAX_SURFACES],
    pipelines: &'a [Option<Pipeline>; MAX_PIPELINES],
    max_vertex_count: u32,
}

impl ResourceValidator for ServiceValidator<'_> {
    fn validate_buffer(
        &mut self,
        owner: ContextId,
        id: BufferId,
        offset: u64,
        length: u64,
        write: bool,
    ) -> Result<(), StatusCode> {
        self.memory
            .validate_access(owner, id, offset, length, write)
    }

    fn validate_pipeline(&mut self, owner: ContextId, id: PipelineId) -> Result<(), StatusCode> {
        let pipeline = self
            .pipelines
            .iter()
            .flatten()
            .find(|p| p.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if pipeline.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        pipeline.validate()
    }

    fn validate_surface(&mut self, owner: ContextId, id: SurfaceId) -> Result<(), StatusCode> {
        let surface = self
            .surfaces
            .iter()
            .flatten()
            .find(|s| s.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if surface.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        surface.validate()?;
        match surface.state {
            SurfaceState::Ready | SurfaceState::PresentPending => Ok(()),
            _ => Err(StatusCode::InvalidState),
        }
    }

    fn max_vertex_count(&self) -> u32 {
        self.max_vertex_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::PixelFormat;
    use crate::memory::usage;
    use crate::shader::{Vec4, ONE};

    fn service() -> GraphicsService {
        GraphicsService::software(MemoryConfig {
            va_base: 0x1000_0000,
            va_size: 64 * 1024 * 1024,
            max_total_bytes: 32 * 1024 * 1024,
            max_owner_bytes: 16 * 1024 * 1024,
            max_owner_buffers: 64,
        })
        .unwrap()
    }

    fn context(s: &mut GraphicsService) -> ContextId {
        s.create_context(
            42,
            1000,
            feature::VERTEX_SHADER
                | feature::FRAGMENT_SHADER
                | feature::TEXTURE_2D
                | feature::RENDER_TARGET
                | feature::FENCES,
            8 * 1024 * 1024,
            0,
        )
        .unwrap()
    }

    fn render_buffer(s: &mut GraphicsService, owner: ContextId) -> BufferId {
        s.allocate_buffer(
            owner,
            BufferDesc::new(
                64 * 1024,
                usage::VERTEX | usage::RENDER_TARGET | usage::TRANSFER_DST,
                crate::memory::MemoryClass::Shared,
            ),
        )
        .unwrap()
    }

    #[test]
    fn context_creation_is_conservative() {
        let mut s = service();
        assert_eq!(
            s.create_context(1, 1, feature::COMPUTE_SHADER, 4096, 0),
            Err(StatusCode::Unsupported)
        );
        let c = context(&mut s);
        assert!(c.is_valid());
        assert_eq!(s.stats().contexts, 1);
    }

    #[test]
    fn buffer_quota_is_enforced_at_service_level() {
        let mut s = service();
        let c = context(&mut s);
        let desc = BufferDesc::new(
            4 * 1024 * 1024,
            usage::VERTEX,
            crate::memory::MemoryClass::Shared,
        );
        s.allocate_buffer(c, desc).unwrap();
        s.allocate_buffer(c, desc).unwrap();
        assert_eq!(s.allocate_buffer(c, desc), Err(StatusCode::QuotaExceeded));
    }

    #[test]
    fn surfaces_require_owner_and_render_target_usage() {
        let mut s = service();
        let c = context(&mut s);
        let vertex = s
            .allocate_buffer(
                c,
                BufferDesc::new(4096, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        assert_eq!(
            s.create_surface(c, vertex, 32, 32, 128, PixelFormat::Rgba8Unorm),
            Err(StatusCode::PermissionDenied)
        );
        let target = render_buffer(&mut s, c);
        let surface = s
            .create_surface(c, target, 64, 64, 256, PixelFormat::Rgba8Unorm)
            .unwrap();
        assert!(surface.is_valid());
    }

    #[test]
    fn surface_must_fit_its_buffer() {
        let mut s = service();
        let c = context(&mut s);
        let target = render_buffer(&mut s, c);
        assert_eq!(
            s.create_surface(c, target, 512, 512, 2048, PixelFormat::Rgba8Unorm),
            Err(StatusCode::OutOfRange)
        );
    }

    #[test]
    fn command_batch_is_validated_before_submission() {
        let mut s = service();
        let c = context(&mut s);
        let target = render_buffer(&mut s, c);
        let surface = s
            .create_surface(c, target, 64, 64, 256, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s
            .create_pipeline(
                c,
                stage::DRAW,
                feature::VERTEX_SHADER | feature::FRAGMENT_SHADER,
                7,
            )
            .unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::set_pipeline(pipeline))
            .unwrap();
        s.push_command(c, cb, Command::draw(target, 0, 3, 1, surface))
            .unwrap();
        assert_eq!(s.submit(c, cb, 0, 100), Err(StatusCode::InvalidState));
        let summary = s.validate_command_buffer(c, cb).unwrap();
        assert_eq!(summary.draws, 1);
        let fence = s.submit(c, cb, 10, 100).unwrap();
        assert_eq!(s.complete(c, fence, 20), Ok(()));
        assert_eq!(s.stats().completed, 1);
    }

    #[test]
    fn cross_context_resource_is_rejected() {
        let mut s = service();
        let a = context(&mut s);
        let features = s.capabilities().features;
        let b = s
            .create_context(43, 1001, features, 1024 * 1024, 0)
            .unwrap();
        let buffer = render_buffer(&mut s, a);
        let surface = s
            .create_surface(a, buffer, 16, 16, 64, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s
            .create_pipeline(
                a,
                stage::DRAW,
                feature::VERTEX_SHADER | feature::FRAGMENT_SHADER,
                1,
            )
            .unwrap();
        let cb = s.create_command_buffer(b).unwrap();
        s.push_command(b, cb, Command::set_pipeline(pipeline))
            .unwrap();
        assert_eq!(
            s.validate_command_buffer(b, cb),
            Err(StatusCode::PermissionDenied)
        );
        s.push_command(b, cb, Command::draw(buffer, 0, 3, 1, surface))
            .unwrap();
        assert!(s.validate_command_buffer(b, cb).is_err());
    }

    #[test]
    fn timed_out_fence_faults_the_batch_and_context_recovers() {
        let mut s = service();
        let c = context(&mut s);
        let target = render_buffer(&mut s, c);
        let surface = s
            .create_surface(c, target, 8, 8, 32, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s
            .create_pipeline(
                c,
                stage::DRAW,
                feature::VERTEX_SHADER | feature::FRAGMENT_SHADER,
                1,
            )
            .unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::set_pipeline(pipeline))
            .unwrap();
        s.push_command(c, cb, Command::draw(target, 0, 3, 1, surface))
            .unwrap();
        s.validate_command_buffer(c, cb).unwrap();
        let fence = s.submit(c, cb, 0, 5).unwrap();
        assert_eq!(s.poll(c, fence, 10), Ok(FenceState::TimedOut));
        assert_eq!(s.fault_count(), 1);
        assert_eq!(s.recover_context(c, 11), Ok(0));
    }

    #[test]
    fn destroying_a_context_releases_its_resources() {
        let mut s = service();
        let c = context(&mut s);
        let _buffer = render_buffer(&mut s, c);
        let _cb = s.create_command_buffer(c).unwrap();
        let released = s.destroy_context(c).unwrap();
        assert!(released >= 2);
        assert_eq!(s.stats().contexts, 0);
        assert_eq!(s.memory_stats().buffers, 0);
        assert_eq!(s.destroy_context(c), Err(StatusCode::InvalidHandle));
    }

    #[test]
    fn a_context_with_inflight_work_cannot_be_destroyed() {
        let mut s = service();
        let c = context(&mut s);
        let target = render_buffer(&mut s, c);
        let surface = s
            .create_surface(c, target, 8, 8, 32, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s
            .create_pipeline(
                c,
                stage::DRAW,
                feature::VERTEX_SHADER | feature::FRAGMENT_SHADER,
                1,
            )
            .unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::set_pipeline(pipeline))
            .unwrap();
        s.push_command(c, cb, Command::draw(target, 0, 3, 1, surface))
            .unwrap();
        s.validate_command_buffer(c, cb).unwrap();
        s.submit(c, cb, 0, 100).unwrap();
        assert_eq!(s.destroy_context(c), Err(StatusCode::Busy));
    }

    #[repr(align(4096))]
    struct Aligned<const N: usize>([u8; N]);

    fn vertex_data(count: u32) -> Aligned<16384> {
        let mut memory = Aligned::<16384>([0; 16384]);
        let vertices = unsafe {
            core::slice::from_raw_parts_mut(
                memory.0.as_mut_ptr() as *mut RasterVertex,
                count as usize,
            )
        };
        for (index, vertex) in vertices.iter_mut().enumerate() {
            *vertex = RasterVertex::new(
                Vec4::new(
                    if index == 1 { 3 * ONE } else { -ONE },
                    if index == 2 { 3 * ONE } else { -ONE },
                    0,
                    ONE,
                ),
                Vec4::new(ONE, 0, 0, ONE),
                Vec4::ZERO,
            );
        }
        memory
    }

    #[test]
    fn software_draw_executes_and_completes_a_fence() {
        let mut s = service();
        let features = s.capabilities().features;
        let c = s
            .create_context(7, 1000, features, 8 * 1024 * 1024, 0)
            .unwrap();
        let vertex_memory = vertex_data(3);
        let mut target_memory = Aligned::<16384>([0; 16384]);
        let vertex_backing = crate::memory::Backing {
            cpu_addr: vertex_memory.0.as_ptr() as u64,
            dma_addr: vertex_memory.0.as_ptr() as u64,
            bytes: 16384,
        };
        let target_backing = crate::memory::Backing {
            cpu_addr: target_memory.0.as_mut_ptr() as u64,
            dma_addr: target_memory.0.as_mut_ptr() as u64,
            bytes: 16384,
        };
        let vertex = s
            .allocate_buffer(
                c,
                BufferDesc::new(16384, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        let target = s
            .allocate_buffer(
                c,
                BufferDesc::new(
                    16384,
                    usage::RENDER_TARGET | usage::TRANSFER_DST,
                    crate::memory::MemoryClass::Shared,
                ),
            )
            .unwrap();
        s.bind_buffer_backing(c, vertex, vertex_backing).unwrap();
        s.bind_buffer_backing(c, target, target_backing).unwrap();
        let surface = s
            .create_surface(c, target, 32, 32, 128, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s.create_pipeline(c, stage::DRAW, 0, 7).unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::set_pipeline(pipeline))
            .unwrap();
        s.push_command(c, cb, Command::draw(vertex, 0, 3, 1, surface))
            .unwrap();
        s.push_command(c, cb, Command::present(surface, 0, 0))
            .unwrap();
        s.validate_command_buffer(c, cb).unwrap();
        let fence = s.submit(c, cb, 0, 100).unwrap();
        let stats = s.execute_software(c, cb).unwrap();
        assert_eq!(stats.draws, 1);
        assert_eq!(stats.triangles, 1);
        assert!(stats.pixels > 0);
        // A batch that already executed cannot run (or present) again.
        assert_eq!(s.execute_software(c, cb), Err(StatusCode::InvalidState));
        s.complete(c, fence, 1).unwrap();
        let center = (16 * 32 + 16) * 4;
        let pixel = u32::from_le_bytes([
            target_memory.0[center],
            target_memory.0[center + 1],
            target_memory.0[center + 2],
            target_memory.0[center + 3],
        ]);
        assert_ne!(pixel, 0);
    }

    #[test]
    fn free_and_destroy_return_dma_backing() {
        let mut s = service();
        let c = context(&mut s);
        let mut memory = Aligned::<4096>([0; 4096]);
        let backing = crate::memory::Backing {
            cpu_addr: memory.0.as_mut_ptr() as u64,
            dma_addr: memory.0.as_mut_ptr() as u64,
            bytes: 4096,
        };
        let buffer = s
            .allocate_buffer(
                c,
                BufferDesc::new(4096, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        s.bind_buffer_backing(c, buffer, backing).unwrap();
        assert_eq!(
            s.free_buffer_with_backing(c, buffer).unwrap(),
            Some(backing)
        );

        let second = s
            .allocate_buffer(
                c,
                BufferDesc::new(4096, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        s.bind_buffer_backing(c, second, backing).unwrap();
        let mut out = [crate::memory::Backing::default(); 8];
        let (released, collected) = s.destroy_context_collecting(c, &mut out).unwrap();
        assert!(released >= 1);
        assert_eq!(collected, 1);
        assert_eq!(out[0], backing);
    }

    #[test]
    fn software_execution_rejects_aliased_vertex_and_target() {
        let mut s = service();
        let features = s.capabilities().features;
        let c = s
            .create_context(8, 1000, features, 8 * 1024 * 1024, 0)
            .unwrap();
        let mut memory = Aligned::<16384>([0; 16384]);
        let backing = crate::memory::Backing {
            cpu_addr: memory.0.as_mut_ptr() as u64,
            dma_addr: memory.0.as_mut_ptr() as u64,
            bytes: 16384,
        };
        let shared = s
            .allocate_buffer(
                c,
                BufferDesc::new(
                    16384,
                    usage::VERTEX | usage::RENDER_TARGET | usage::TRANSFER_DST,
                    crate::memory::MemoryClass::Shared,
                ),
            )
            .unwrap();
        s.bind_buffer_backing(c, shared, backing).unwrap();
        let surface = s
            .create_surface(c, shared, 32, 32, 128, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s.create_pipeline(c, stage::DRAW, 0, 1).unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::set_pipeline(pipeline))
            .unwrap();
        s.push_command(c, cb, Command::draw(shared, 0, 3, 1, surface))
            .unwrap();
        s.validate_command_buffer(c, cb).unwrap();
        s.submit(c, cb, 0, 10).unwrap();
        assert_eq!(s.execute_software(c, cb), Err(StatusCode::InvalidArgument));
    }

    #[test]
    fn software_backend_never_reports_hardware_acceleration() {
        let s = service();
        assert!(!s.backend().hardware_accelerated());
        assert_eq!(s.stats().hardware_accelerated, 0);
        assert_eq!(
            s.device_info().backend,
            crate::driver::BackendKind::Software as u16
        );
    }

    /* -----------------------------------------------------------------
     * Virgl backend
     * ----------------------------------------------------------------- */

    #[derive(Default)]
    struct MockSink {
        next: u32,
        views: Vec<VirglBufferView>,
        stream: Vec<u32>,
        submits: u32,
        readback: Vec<BufferId>,
    }

    impl VirglSink for MockSink {
        fn resource(
            &mut self,
            _owner: ContextId,
            view: VirglBufferView,
        ) -> Result<u32, StatusCode> {
            self.views.push(view);
            self.next += 1;
            Ok(self.next)
        }

        fn submit(
            &mut self,
            _owner: ContextId,
            stream: &[u32],
            readback: &[BufferId],
        ) -> Result<(), StatusCode> {
            self.submits += 1;
            self.stream.extend_from_slice(stream);
            self.readback.extend_from_slice(readback);
            Ok(())
        }
    }

    fn walk_virgl(words: &[u32]) {
        let mut index = 0;
        while index < words.len() {
            let header = words[index];
            let opcode = (header & 0xff) as u8;
            assert!(opcode <= crate::virgl::cmd::GET_PIPE_RESOURCE_LAYOUT);
            let length = (header >> 16) as usize;
            assert!(index + length < words.len(), "command overruns the stream");
            index += length + 1;
        }
        assert_eq!(index, words.len());
    }

    fn virgl_service() -> GraphicsService {
        let mut caps = crate::capability::Capabilities::software();
        caps.identity = crate::capability::DeviceIdentity::virtio(0x1050);
        caps.features |= feature::VIRTIO_VIRGL | feature::PRESENT_3D;
        GraphicsService::new(
            MemoryConfig {
                va_base: 0x1000_0000,
                va_size: 64 * 1024 * 1024,
                max_total_bytes: 32 * 1024 * 1024,
                max_owner_bytes: 16 * 1024 * 1024,
                max_owner_buffers: 64,
            },
            BackendStatus {
                kind: crate::driver::BackendKind::VirtioGpuVirgl,
                level: AccelerationLevel::Gpu3d,
                initialized: true,
                capabilities: caps,
                reason: "virgl context verified",
            },
        )
        .unwrap()
    }

    #[test]
    fn virgl_draw_encodes_a_valid_stream_and_requests_readback() {
        let mut s = virgl_service();
        let features = s.capabilities().features;
        let c = s.create_context(9, 1000, features, 8 * 1024 * 1024, 0).unwrap();
        let mut vertex_memory = vertex_data(3);
        let mut target_memory = Aligned::<16384>([0; 16384]);
        let vertex_backing = crate::memory::Backing {
            cpu_addr: vertex_memory.0.as_mut_ptr() as u64,
            dma_addr: vertex_memory.0.as_mut_ptr() as u64,
            bytes: 16384,
        };
        let target_backing = crate::memory::Backing {
            cpu_addr: target_memory.0.as_mut_ptr() as u64,
            dma_addr: target_memory.0.as_mut_ptr() as u64,
            bytes: 16384,
        };
        let vertex = s
            .allocate_buffer(
                c,
                BufferDesc::new(16384, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        let target = s
            .allocate_buffer(
                c,
                BufferDesc::new(
                    16384,
                    usage::RENDER_TARGET | usage::TRANSFER_DST,
                    crate::memory::MemoryClass::Shared,
                ),
            )
            .unwrap();
        s.bind_buffer_backing(c, vertex, vertex_backing).unwrap();
        s.bind_buffer_backing(c, target, target_backing).unwrap();
        let surface = s
            .create_surface(c, target, 32, 32, 128, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s.create_pipeline(c, stage::DRAW, 0, 7).unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::set_pipeline(pipeline))
            .unwrap();
        s.push_command(c, cb, Command::draw(vertex, 0, 3, 1, surface))
            .unwrap();
        s.push_command(c, cb, Command::present(surface, 0, 0))
            .unwrap();
        s.validate_command_buffer(c, cb).unwrap();
        let _fence = s.submit(c, cb, 0, 100).unwrap();
        let mut sink = MockSink::default();
        let stats = s.execute_virgl(c, cb, &mut sink).unwrap();
        assert_eq!(stats.draws, 1);
        assert!(stats.submitted_dwords > 0);
        assert_eq!(sink.submits, 1);
        // Vertex buffer and render target were exposed, with geometry only
        // for the surface.
        assert_eq!(sink.views.len(), 2);
        assert_eq!(sink.views[0].width, 0);
        assert_eq!(sink.views[1].width, 32);
        assert_eq!(sink.views[1].stride, 128);
        assert_eq!(sink.readback, [target]);
        walk_virgl(&sink.stream);
        assert!(sink
            .stream
            .iter()
            .any(|word| (word & 0xff) == crate::virgl::cmd::DRAW_VBO as u32));
    }

    #[test]
    fn virgl_execution_requires_a_virgl_backend() {
        let mut s = service();
        let mut sink = MockSink::default();
        assert_eq!(
            s.execute_virgl(Handle(1), 0, &mut sink),
            Err(StatusCode::Unsupported)
        );
    }

    #[test]
    fn virgl_execution_rejects_unsubmitted_batches() {
        let mut s = virgl_service();
        let features = s.capabilities().features;
        let c = s.create_context(9, 1000, features, 8 * 1024 * 1024, 0).unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::signal()).unwrap();
        let mut sink = MockSink::default();
        assert_eq!(
            s.execute_virgl(c, cb, &mut sink),
            Err(StatusCode::InvalidState)
        );
        s.validate_command_buffer(c, cb).unwrap();
        let fence = s.submit(c, cb, 0, 10).unwrap();
        s.execute_virgl(c, cb, &mut sink).unwrap();
        s.complete(c, fence, 1).unwrap();
        // A completed batch cannot be executed again.
        assert_eq!(
            s.execute_virgl(c, cb, &mut sink),
            Err(StatusCode::InvalidState)
        );
    }

    #[test]
    fn sdf_pipeline_lowers_to_a_valid_fragment_program() {
        let pipeline = Pipeline {
            features: feature::SDF_ROUNDED_RECT,
            ..Pipeline::default()
        };
        let program = fragment_for(&pipeline).unwrap();
        let lowered = crate::tgsi::lower(&program).unwrap();
        assert!(lowered.bytes().len() > 2);
        assert!(lowered.as_str().contains("ABS TEMP[32]"));
        assert!(lowered.as_str().trim_end_matches('\0').ends_with("END\n"));
    }

    #[test]
    fn two_buffers_cannot_share_one_dma_backing() {
        let mut s = service();
        let c = context(&mut s);
        let mut memory = Aligned::<4096>([0; 4096]);
        let backing = Backing {
            cpu_addr: memory.0.as_mut_ptr() as u64,
            dma_addr: memory.0.as_mut_ptr() as u64,
            bytes: 4096,
        };
        let first = s
            .allocate_buffer(
                c,
                BufferDesc::new(4096, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        let second = s
            .allocate_buffer(
                c,
                BufferDesc::new(4096, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        s.bind_buffer_backing(c, first, backing).unwrap();
        assert_eq!(
            s.bind_buffer_backing(c, second, backing),
            Err(StatusCode::InvalidArgument)
        );
    }

    #[test]
    fn destroy_context_does_not_drop_dma_backings() {
        let mut s = service();
        let c = context(&mut s);
        let mut memory = Aligned::<4096>([0; 4096]);
        let backing = Backing {
            cpu_addr: memory.0.as_mut_ptr() as u64,
            dma_addr: memory.0.as_mut_ptr() as u64,
            bytes: 4096,
        };
        let buffer = s
            .allocate_buffer(
                c,
                BufferDesc::new(4096, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        s.bind_buffer_backing(c, buffer, backing).unwrap();
        assert_eq!(s.destroy_context(c), Err(StatusCode::Busy));
        let mut out = [Backing::default(); 4];
        let (_, collected) = s.destroy_context_collecting(c, &mut out).unwrap();
        assert_eq!(collected, 1);
        assert_eq!(out[0], backing);
    }

    #[test]
    fn polling_a_timed_out_fence_faults_once() {
        let mut s = service();
        let c = context(&mut s);
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::signal()).unwrap();
        s.validate_command_buffer(c, cb).unwrap();
        let fence = s.submit(c, cb, 0, 5).unwrap();
        assert_eq!(s.poll(c, fence, 10), Ok(FenceState::TimedOut));
        assert_eq!(s.poll(c, fence, 20), Ok(FenceState::TimedOut));
        assert_eq!(s.fault_count(), 1);
    }

    #[test]
    fn unaligned_vertex_offsets_are_rejected() {
        let mut s = service();
        let features = s.capabilities().features;
        let c = s
            .create_context(7, 1000, features, 8 * 1024 * 1024, 0)
            .unwrap();
        let vertices = vertex_data(3);
        let mut target_memory = Aligned::<16384>([0; 16384]);
        let vertex = s
            .allocate_buffer(
                c,
                BufferDesc::new(16384, usage::VERTEX, crate::memory::MemoryClass::Shared),
            )
            .unwrap();
        let target = s
            .allocate_buffer(
                c,
                BufferDesc::new(
                    16384,
                    usage::RENDER_TARGET | usage::TRANSFER_DST,
                    crate::memory::MemoryClass::Shared,
                ),
            )
            .unwrap();
        s.bind_buffer_backing(
            c,
            vertex,
            Backing {
                cpu_addr: vertices.0.as_ptr() as u64,
                dma_addr: vertices.0.as_ptr() as u64,
                bytes: 16384,
            },
        )
        .unwrap();
        s.bind_buffer_backing(
            c,
            target,
            Backing {
                cpu_addr: target_memory.0.as_mut_ptr() as u64,
                dma_addr: target_memory.0.as_mut_ptr() as u64,
                bytes: 16384,
            },
        )
        .unwrap();
        let surface = s
            .create_surface(c, target, 32, 32, 128, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = s.create_pipeline(c, stage::DRAW, 0, 1).unwrap();
        let cb = s.create_command_buffer(c).unwrap();
        s.push_command(c, cb, Command::set_pipeline(pipeline))
            .unwrap();
        let mut draw = Command::draw(vertex, 0, 3, 1, surface);
        draw.offset = 2;
        s.push_command(c, cb, draw).unwrap();
        s.validate_command_buffer(c, cb).unwrap();
        s.submit(c, cb, 0, 100).unwrap();
        assert_eq!(s.execute_software(c, cb), Err(StatusCode::InvalidArgument));
    }
}
