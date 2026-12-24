//! Virtio-GPU 3D driver logic above the control-queue transport.
//!
//! This layer speaks the 3D half of the Virtio-GPU specification (capsets,
//! contexts, 3D resources, transfers and Virgl command submission) on top of
//! the same control queue the 2D path uses.  It does not itself claim that a
//! 3D context exists: a backend is only reported as `Gpu3d` after the device
//! accepted a context, attached a 3D resource and executed a submitted Virgl
//! command that the caller verified.

use crate::virtio_2d::{ControlQueue, VirtioGpu2d, VirtioGpuError};
use crate::virtio_gpu::{
    capset, cmd, format, Box3d, GpuFeatures, MemEntry, Rect, resp, CONTROL_QUEUE,
};

pub const MAX_3D_CONTEXTS: usize = 4;
pub const MAX_3D_RESOURCES: usize = 16;
/// Serialization scratch for one request: header + payload + Virgl stream.
pub const SUBMIT_REQUEST_MAX: usize = 64 * 1024;
/// Upper bound for a capset data response body.
pub const CAPSET_DATA_MAX: usize = 16 * 1024;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Context3d {
    pub id: u32,
    pub capset_id: u32,
    pub attached: u32,
    pub submits: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Resource3d {
    pub id: u32,
    pub target: u32,
    pub format: u32,
    pub bind: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub attached: bool,
    pub context: Option<u32>,
    pub scanout: Option<u32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Capset {
    pub id: u32,
    pub max_version: u32,
    pub max_size: u32,
}

/// A 3D context plus its resource bookkeeping.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct ContextSlot {
    context: Context3d,
    resources: [u32; MAX_3D_RESOURCES],
    resource_count: usize,
}

pub struct VirtioGpu3d<Q: ControlQueue> {
    base: VirtioGpu2d<Q>,
    contexts: [Option<ContextSlot>; MAX_3D_CONTEXTS],
    resources: [Option<Resource3d>; MAX_3D_RESOURCES],
    /// Total bytes attached behind each 3D resource slot.
    backing_bytes: [u64; MAX_3D_RESOURCES],
    /// Last mip level declared at creation, parallel to `resources`.
    levels: [u32; MAX_3D_RESOURCES],
    /// Serialization scratch, heap-backed so the driver never occupies the
    /// kernel stack with control-buffer-sized arrays.
    request: alloc::vec::Vec<u8>,
}

impl<Q: ControlQueue> VirtioGpu3d<Q> {
    pub fn new(queue: Q, features: GpuFeatures) -> Self {
        Self {
            base: VirtioGpu2d::new(queue, features),
            contexts: [None; MAX_3D_CONTEXTS],
            resources: [None; MAX_3D_RESOURCES],
            backing_bytes: [0; MAX_3D_RESOURCES],
            levels: [0; MAX_3D_RESOURCES],
            request: alloc::vec![0u8; SUBMIT_REQUEST_MAX],
        }
    }

    pub fn base(&self) -> &VirtioGpu2d<Q> {
        &self.base
    }

    pub fn base_mut(&mut self) -> &mut VirtioGpu2d<Q> {
        &mut self.base
    }

    /// Reserve the resource-id range below `next` so the 3D table never
    /// collides with ids owned by another layer of the same device.
    pub fn reserve_resource_ids(&mut self, next: u32) {
        self.base.reserve_resource_ids(next);
    }

    pub const fn features(&self) -> GpuFeatures {
        self.base.features()
    }

    pub const fn virgl_negotiated(&self) -> bool {
        self.base.features().virgl()
    }

    pub fn context(&self, id: u32) -> Option<Context3d> {
        self.contexts
            .iter()
            .flatten()
            .find(|slot| slot.context.id == id)
            .map(|slot| slot.context)
    }

    pub fn contexts(&self) -> impl Iterator<Item = Context3d> + '_ {
        self.contexts.iter().flatten().map(|slot| slot.context)
    }

    pub fn resource(&self, id: u32) -> Option<Resource3d> {
        self.resources
            .iter()
            .flatten()
            .find(|resource| resource.id == id)
            .copied()
    }

    /* -----------------------------------------------------------------
     * Capsets
     * ----------------------------------------------------------------- */

    /// `GET_CAPSET_INFO` for one capset index.
    pub fn query_capset(&mut self, index: u32) -> Result<Capset, VirtioGpuError> {
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::GET_CAPSET_INFO, fence, 0);
            writer.u32(index);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_CAPSET_INFO,
            fence,
        )?;
        Ok(Capset {
            id: read_u32(&response, 24).ok_or(VirtioGpuError::MalformedResponse)?,
            max_version: read_u32(&response, 28).ok_or(VirtioGpuError::MalformedResponse)?,
            max_size: read_u32(&response, 32).ok_or(VirtioGpuError::MalformedResponse)?,
        })
    }

    /// `GET_CAPSET`: the device's capability block.  `out` receives the data
    /// after the 24-byte control header.
    pub fn get_capset(
        &mut self,
        id: u32,
        version: u32,
        out: &mut [u8],
    ) -> Result<usize, VirtioGpuError> {
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::GET_CAPSET, fence, 0);
            writer.u32(id);
            writer.u32(version);
            writer.len()
        };
        let mut response = alloc::vec![0u8; 24 + CAPSET_DATA_MAX];
        let len = self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_CAPSET,
            fence,
        )?;
        let data = len.saturating_sub(24);
        let copied = data.min(out.len());
        out[..copied].copy_from_slice(&response[24..24 + copied]);
        Ok(data)
    }

    /* -----------------------------------------------------------------
     * Contexts
     * ----------------------------------------------------------------- */

    /// `CTX_CREATE`.  `capset_id` is the capset the context will speak;
    /// `context_init` is set for devices that negotiated CONTEXT_INIT and
    /// left zero for legacy Virgl contexts.
    pub fn create_context(
        &mut self,
        id: u32,
        capset_id: u32,
        context_init: bool,
        debug_name: &str,
    ) -> Result<u32, VirtioGpuError> {
        if id == 0 || debug_name.len() > 64 {
            return Err(VirtioGpuError::InvalidRect);
        }
        if self.context(id).is_some() {
            return Err(VirtioGpuError::OutOfResources);
        }
        let slot = self
            .contexts
            .iter()
            .position(|entry| entry.is_none())
            .ok_or(VirtioGpuError::OutOfResources)?;
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::CTX_CREATE, fence, id);
            writer.u32(debug_name.len() as u32);
            writer.u32(if context_init { capset_id & 0xff } else { 0 });
            let mut name = [0u8; 64];
            name[..debug_name.len()].copy_from_slice(debug_name.as_bytes());
            writer.bytes(&name);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        self.contexts[slot] = Some(ContextSlot {
            context: Context3d {
                id,
                capset_id,
                attached: 0,
                submits: 0,
            },
            resources: [0; MAX_3D_RESOURCES],
            resource_count: 0,
        });
        Ok(id)
    }

    /// `CTX_DESTROY`, detaching every tracked resource first.
    pub fn destroy_context(&mut self, id: u32) -> Result<(), VirtioGpuError> {
        let slot = self
            .contexts
            .iter()
            .position(|entry| entry.is_some_and(|slot| slot.context.id == id))
            .ok_or(VirtioGpuError::InvalidContext)?;
        let tracked = self.contexts[slot].ok_or(VirtioGpuError::InvalidContext)?;
        for index in 0..tracked.resource_count {
            let resource = tracked.resources[index];
            if let Err(error) = self.detach_resource(id, resource) {
                if error != VirtioGpuError::InvalidResource {
                    return Err(error);
                }
            }
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::CTX_DESTROY, fence, id);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        self.contexts[slot] = None;
        Ok(())
    }

    fn context_slot_mut(&mut self, id: u32) -> Result<&mut ContextSlot, VirtioGpuError> {
        self.contexts
            .iter_mut()
            .flatten()
            .find(|slot| slot.context.id == id)
            .ok_or(VirtioGpuError::InvalidContext)
    }

    /// `CTX_ATTACH_RESOURCE` for a resource owned by another layer (for
    /// example a 2D scanout resource that the Virgl context will render
    /// into).  No ownership bookkeeping is recorded here.
    pub fn attach_external_resource(
        &mut self,
        context: u32,
        resource: u32,
    ) -> Result<(), VirtioGpuError> {
        if self.context(context).is_none() {
            return Err(VirtioGpuError::InvalidContext);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::CTX_ATTACH_RESOURCE, fence, context);
            writer.u32(resource);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base
            .submit_control_raw(&self.request[..length], &mut response, resp::OK_NODATA, fence)
            .map(|_| ())
    }

    /// `CTX_DETACH_RESOURCE` counterpart of [`Self::attach_external_resource`].
    pub fn detach_external_resource(
        &mut self,
        context: u32,
        resource: u32,
    ) -> Result<(), VirtioGpuError> {
        if self.context(context).is_none() {
            return Err(VirtioGpuError::InvalidContext);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::CTX_DETACH_RESOURCE, fence, context);
            writer.u32(resource);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base
            .submit_control_raw(&self.request[..length], &mut response, resp::OK_NODATA, fence)
            .map(|_| ())
    }

    /// `CTX_ATTACH_RESOURCE`: the context may then reference the resource.
    pub fn attach_resource(&mut self, context: u32, resource: u32) -> Result<(), VirtioGpuError> {
        let entry = self.resource_slot(resource)?;
        if self.context(context).is_none() {
            return Err(VirtioGpuError::InvalidContext);
        }
        if self.resources[entry]
            .is_some_and(|resource| resource.context.is_some_and(|id| id != context))
        {
            return Err(VirtioGpuError::ResourceInUse);
        }
        if self.context_slot_mut(context)?.resource_count >= MAX_3D_RESOURCES {
            return Err(VirtioGpuError::OutOfResources);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::CTX_ATTACH_RESOURCE, fence, context);
            writer.u32(resource);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        let slot = self.context_slot_mut(context)?;
        slot.resources[slot.resource_count] = resource;
        slot.resource_count += 1;
        slot.context.attached = slot.context.attached.saturating_add(1);
        if let Some(entry) = self.resources[entry].as_mut() {
            entry.context = Some(context);
        }
        Ok(())
    }

    /// `CTX_DETACH_RESOURCE`.
    pub fn detach_resource(&mut self, context: u32, resource: u32) -> Result<(), VirtioGpuError> {
        let entry = self.resource_slot(resource)?;
        if self.context(context).is_none() {
            return Err(VirtioGpuError::InvalidContext);
        }
        if self.resources[entry].is_none_or(|resource| resource.context != Some(context)) {
            return Err(VirtioGpuError::InvalidResource);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::CTX_DETACH_RESOURCE, fence, context);
            writer.u32(resource);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        let slot = self.context_slot_mut(context)?;
        if let Some(index) = slot.resources[..slot.resource_count]
            .iter()
            .position(|id| *id == resource)
        {
            slot.resources[index] = slot.resources[slot.resource_count - 1];
            slot.resource_count -= 1;
        }
        slot.context.attached = slot.context.attached.saturating_sub(1);
        if let Some(entry) = self.resources[entry].as_mut() {
            entry.context = None;
        }
        Ok(())
    }

    /* -----------------------------------------------------------------
     * 3D resources
     * ----------------------------------------------------------------- */

    /// `RESOURCE_CREATE_3D`.  Returns the allocated resource id.
    pub fn create_resource(
        &mut self,
        target: u32,
        pixel_format: u32,
        bind: u32,
        width: u32,
        height: u32,
        depth: u32,
        array_size: u32,
        last_level: u32,
        nr_samples: u32,
        flags: u32,
    ) -> Result<u32, VirtioGpuError> {
        if width == 0
            || height == 0
            || depth == 0
            || array_size == 0
            || pixel_format == 0
            || bind == 0
        {
            return Err(VirtioGpuError::InvalidRect);
        }
        let slot = self
            .resources
            .iter()
            .position(|entry| entry.is_none())
            .ok_or(VirtioGpuError::OutOfResources)?;
        let id = self.base.allocate_resource_id()?;
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::RESOURCE_CREATE_3D, fence, 0);
            writer.u32(id);
            writer.u32(target);
            writer.u32(pixel_format);
            writer.u32(bind);
            writer.u32(width);
            writer.u32(height);
            writer.u32(depth);
            writer.u32(array_size);
            writer.u32(last_level);
            writer.u32(nr_samples);
            writer.u32(flags);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        self.resources[slot] = Some(Resource3d {
            id,
            target,
            format: pixel_format,
            bind,
            width,
            height,
            depth,
            attached: false,
            context: None,
            scanout: None,
        });
        self.levels[slot] = last_level;
        Ok(id)
    }

    fn resource_slot(&self, id: u32) -> Result<usize, VirtioGpuError> {
        if id == 0 {
            return Err(VirtioGpuError::InvalidResource);
        }
        self.resources
            .iter()
            .position(|entry| entry.is_some_and(|resource| resource.id == id))
            .ok_or(VirtioGpuError::InvalidResource)
    }

    fn attached_resource(&self, id: u32) -> Result<Resource3d, VirtioGpuError> {
        let slot = self.resource_slot(id)?;
        let resource = self.resources[slot].ok_or(VirtioGpuError::InvalidResource)?;
        if !resource.attached {
            return Err(VirtioGpuError::NotAttached);
        }
        Ok(resource)
    }

    /// `RESOURCE_ATTACH_BACKING` for a 3D resource.
    pub fn attach_backing(&mut self, resource: u32, entries: &[MemEntry]) -> Result<(), VirtioGpuError> {
        if entries.is_empty() || entries.len() > 16 {
            return Err(VirtioGpuError::InvalidBacking);
        }
        let mut total = 0u64;
        for entry in entries {
            if entry.length == 0 || entry.addr.checked_add(entry.length as u64).is_none() {
                return Err(VirtioGpuError::InvalidBacking);
            }
            total = total
                .checked_add(entry.length as u64)
                .ok_or(VirtioGpuError::InvalidBacking)?;
        }
        let slot = self.resource_slot(resource)?;
        if self.resources[slot].is_some_and(|entry| entry.attached) {
            return Err(VirtioGpuError::AlreadyAttached);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::RESOURCE_ATTACH_BACKING, fence, 0);
            writer.u32(resource);
            writer.u32(entries.len() as u32);
            for entry in entries {
                writer.u64(entry.addr);
                writer.u32(entry.length);
                writer.u32(0);
            }
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        if let Some(entry) = self.resources[slot].as_mut() {
            entry.attached = true;
        }
        self.backing_bytes[slot] = total;
        Ok(())
    }

    /// `RESOURCE_UNREF` for a 3D resource.  A resource still attached to a
    /// context or a scanout is refused so the caller detaches explicitly.
    pub fn destroy_resource(&mut self, resource: u32) -> Result<(), VirtioGpuError> {
        let slot = self.resource_slot(resource)?;
        let entry = self.resources[slot].ok_or(VirtioGpuError::InvalidResource)?;
        if entry.context.is_some() || entry.scanout.is_some() {
            return Err(VirtioGpuError::ResourceInUse);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::RESOURCE_UNREF, fence, 0);
            writer.u32(resource);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        self.resources[slot] = None;
        self.backing_bytes[slot] = 0;
        self.levels[slot] = 0;
        Ok(())
    }

    /// `SET_SCANOUT` for a backed 3D resource.
    pub fn set_scanout(
        &mut self,
        scanout_id: u32,
        resource: u32,
        rect: Rect,
    ) -> Result<(), VirtioGpuError> {
        if scanout_id >= 4 {
            return Err(VirtioGpuError::InvalidRect);
        }
        let entry = self.attached_resource(resource)?;
        check_rect(entry.width, entry.height, rect)?;
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::SET_SCANOUT, fence, 0);
            writer.rect(rect);
            writer.u32(scanout_id);
            writer.u32(resource);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        for slot in self.resources.iter_mut().flatten() {
            if slot.id != resource && slot.scanout == Some(scanout_id) {
                slot.scanout = None;
            }
        }
        let slot = self.resource_slot(resource)?;
        if let Some(slot) = self.resources[slot].as_mut() {
            slot.scanout = Some(scanout_id);
        }
        Ok(())
    }

    /// `RESOURCE_FLUSH` for a 3D resource.
    pub fn flush(&mut self, resource: u32, rect: Rect) -> Result<(), VirtioGpuError> {
        let entry = self.attached_resource(resource)?;
        check_rect(entry.width, entry.height, rect)?;
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::RESOURCE_FLUSH, fence, 0);
            writer.rect(rect);
            writer.u32(resource);
            writer.u32(0);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )
        .map(|_| ())
    }

    /// `TRANSFER_TO_HOST_3D`.
    pub fn transfer_to_host_3d(
        &mut self,
        resource: u32,
        box_: Box3d,
        offset: u64,
        level: u32,
        stride: u32,
        layer_stride: u32,
    ) -> Result<(), VirtioGpuError> {
        self.transfer(resource, box_, offset, level, stride, layer_stride, cmd::TRANSFER_TO_HOST_3D)
    }

    /// `TRANSFER_FROM_HOST_3D`.
    pub fn transfer_from_host_3d(
        &mut self,
        resource: u32,
        box_: Box3d,
        offset: u64,
        level: u32,
        stride: u32,
        layer_stride: u32,
    ) -> Result<(), VirtioGpuError> {
        self.transfer(resource, box_, offset, level, stride, layer_stride, cmd::TRANSFER_FROM_HOST_3D)
    }

    fn transfer(
        &mut self,
        resource: u32,
        box_: Box3d,
        offset: u64,
        level: u32,
        stride: u32,
        layer_stride: u32,
        kind: u32,
    ) -> Result<(), VirtioGpuError> {
        let entry = self.attached_resource(resource)?;
        let slot = self.resource_slot(resource)?;
        if box_.w == 0 || box_.h == 0 || box_.d == 0 {
            return Err(VirtioGpuError::InvalidRect);
        }
        if box_
            .x
            .checked_add(box_.w)
            .is_none_or(|x| x > entry.width)
            || box_
                .y
                .checked_add(box_.h)
                .is_none_or(|y| y > entry.height)
            || box_
                .z
                .checked_add(box_.d)
                .is_none_or(|z| z > entry.depth)
        {
            return Err(VirtioGpuError::InvalidRect);
        }
        let levels = 32 - entry.width.max(entry.height).max(entry.depth).leading_zeros();
        if level >= levels || level > self.levels[slot] {
            return Err(VirtioGpuError::InvalidRect);
        }
        if stride != 0 && stride < box_.w {
            return Err(VirtioGpuError::InvalidRect);
        }
        let row_pitch = if stride != 0 { stride } else { box_.w };
        let layer_pitch = if layer_stride != 0 {
            let minimum = row_pitch
                .checked_mul(box_.h)
                .ok_or(VirtioGpuError::InvalidRect)?;
            if layer_stride < minimum {
                return Err(VirtioGpuError::InvalidRect);
            }
            layer_stride
        } else {
            row_pitch
                .checked_mul(box_.h)
                .ok_or(VirtioGpuError::InvalidRect)?
        };
        let span = (box_.d - 1)
            .checked_mul(layer_pitch)
            .and_then(|bytes| {
                (box_.h - 1)
                    .checked_mul(row_pitch)
                    .and_then(|rows| bytes.checked_add(rows))
            })
            .and_then(|bytes| bytes.checked_add(box_.w))
            .and_then(|bytes| offset.checked_add(bytes as u64))
            .ok_or(VirtioGpuError::InvalidRect)?;
        if span > self.backing_bytes[slot] {
            return Err(VirtioGpuError::InvalidBacking);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(kind, fence, 0);
            writer.u32(box_.x);
            writer.u32(box_.y);
            writer.u32(box_.z);
            writer.u32(box_.w);
            writer.u32(box_.h);
            writer.u32(box_.d);
            writer.u64(offset);
            writer.u32(resource);
            writer.u32(level);
            writer.u32(stride);
            writer.u32(layer_stride);
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )
        .map(|_| ())
    }

    /* -----------------------------------------------------------------
     * Virgl submission
     * ----------------------------------------------------------------- */

    /// `SUBMIT_3D` of a Virgl command stream to a context.
    pub fn submit_3d(&mut self, context: u32, stream: &[u32]) -> Result<(), VirtioGpuError> {
        if stream.is_empty() {
            return Err(VirtioGpuError::Queue);
        }
        if self.context(context).is_none() {
            return Err(VirtioGpuError::InvalidContext);
        }
        let bytes = stream
            .len()
            .checked_mul(4)
            .ok_or(VirtioGpuError::OutOfResources)?;
        if 32 + bytes > SUBMIT_REQUEST_MAX {
            return Err(VirtioGpuError::OutOfResources);
        }
        let fence = self.base.next_fence();
        let length = {
            let mut writer = Writer::new(&mut self.request);
            writer.header(cmd::SUBMIT_3D, fence, context);
            writer.u32(bytes as u32);
            writer.u32(0);
            for word in stream {
                writer.u32(*word);
            }
            writer.len()
        };
        let mut response = [0u8; 64];
        self.base.submit_control_raw(
            &self.request[..length],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        if let Ok(slot) = self.context_slot_mut(context) {
            slot.context.submits = slot.context.submits.saturating_add(1);
        }
        Ok(())
    }

    /// Capability block for a Virtio-GPU device.  The 2D path is always
    /// present, but 3D, shader and Virgl bits are only advertised after the
    /// feature was negotiated, a context exists and a submission succeeded.
    pub fn capabilities(&self) -> crate::capability::Capabilities {
        use crate::capability::{feature, Capabilities, DeviceIdentity};
        let mut caps = Capabilities::unverified(DeviceIdentity::virtio(0x1050));
        caps.features = feature::PRESENT_2D
            | feature::SHARED_MEMORY
            | feature::TEXTURE_2D
            | feature::FENCES;
        caps.shared_memory_bytes = 64 * 1024 * 1024;
        caps.max_buffer_bytes = 64 * 1024 * 1024;
        caps.max_texture_2d = 1920;
        caps.max_render_target = 1920;
        caps.max_queues = 1;
        caps.queue_count = 1;
        let verified_3d = self.virgl_negotiated()
            && self
                .contexts
                .iter()
                .flatten()
                .any(|slot| slot.context.attached > 0 && slot.context.submits > 0);
        if verified_3d {
            caps.features |= feature::PRESENT_3D
                | feature::RENDER_TARGET
                | feature::DEPTH_TEST
                | feature::ALPHA_BLEND
                | feature::VERTEX_SHADER
                | feature::FRAGMENT_SHADER
                | feature::TEXTURE_SAMPLING
                | feature::UNIFORM_BUFFER
                | feature::BUFFER_OBJECTS
                | feature::VIRTIO_VIRGL;
            caps.max_texture_2d = 4096;
            caps.max_render_target = 4096;
            caps.max_buffer_bytes = 256 * 1024 * 1024;
            caps.shared_memory_bytes = 256 * 1024 * 1024;
            caps.shader_model = 1;
        }
        caps
    }

    pub const fn control_queue_index() -> u16 {
        CONTROL_QUEUE
    }
}

fn check_rect(width: u32, height: u32, rect: Rect) -> Result<(), VirtioGpuError> {
    if rect.width == 0 || rect.height == 0 {
        return Err(VirtioGpuError::InvalidRect);
    }
    if rect
        .x
        .checked_add(rect.width)
        .is_none_or(|x| x > width)
        || rect
            .y
            .checked_add(rect.height)
            .is_none_or(|y| y > height)
    {
        return Err(VirtioGpuError::InvalidRect);
    }
    Ok(())
}

/// Byte-oriented request writer for Virtio-GPU control messages.
struct Writer<'a> {
    buffer: &'a mut [u8],
    len: usize,
}

impl<'a> Writer<'a> {
    fn new(buffer: &'a mut [u8]) -> Self {
        Self { buffer, len: 0 }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn bytes(&mut self, value: &[u8]) {
        let end = self.len + value.len();
        self.buffer[self.len..end].copy_from_slice(value);
        self.len = end;
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    /// Control header with the FENCE flag set, so the device echoes the fence.
    fn header(&mut self, kind: u32, fence: u64, ctx: u32) {
        self.u32(kind);
        self.u32(1);
        self.u64(fence);
        self.u32(ctx);
        self.u32(0);
    }

    fn rect(&mut self, rect: Rect) {
        self.u32(rect.x);
        self.u32(rect.y);
        self.u32(rect.width);
        self.u32(rect.height);
    }
}

fn read_u32(buffer: &[u8], offset: usize) -> Option<u32> {
    let bytes = buffer.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Pipe formats used for the 3D render target and vertex buffers.
pub mod pipe_format {
    pub const B8G8R8A8_UNORM: u32 = crate::virgl::pipe::format::B8G8R8A8_UNORM;
    pub const R8G8B8A8_UNORM: u32 = crate::virgl::pipe::format::R8G8B8A8_UNORM;
    pub const R32G32B32A32_SINT: u32 = crate::virgl::pipe::format::R32G32B32A32_SINT;
}

/// Bind flags for a 3D scanout render target.
pub const BIND_RENDER_TARGET_SCANOUT: u32 = crate::virgl::pipe::bind::RENDER_TARGET
    | crate::virgl::pipe::bind::SCANOUT
    | crate::virgl::pipe::bind::DISPLAY_TARGET;

/// Bind flags for a 3D vertex buffer.
pub const BIND_VERTEX_BUFFER: u32 = crate::virgl::pipe::bind::VERTEX_BUFFER;

/// A render-target byte size for a BGRA8 resource.
pub fn bgra8_bytes(width: u32, height: u32) -> Option<u64> {
    (width as u64)
        .checked_mul(height as u64)?
        .checked_mul(4)
}

/// The pixel format used by the 2D scanout resource (kept in sync with the
/// 2D path so a fallback still presents correctly).
pub const SCANOUT_2D_FORMAT: u32 = format::B8G8R8A8_UNORM;

/// A convenience tuple for `(capset_id, context_init)` selection.
pub fn choose_capset(available: &[Capset]) -> Option<(u32, bool)> {
    if available.iter().any(|entry| entry.id == capset::VIRGL2) {
        Some((capset::VIRGL2, true))
    } else if available.iter().any(|entry| entry.id == capset::VIRGL) {
        Some((capset::VIRGL, false))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virgl::{cmd as vcmd, CommandStream, HandleAllocator};
    use core::cell::RefCell;
    use std::rc::Rc;

    /// Device-side model of the control queue: decodes each request, keeps a
    /// record of what the "host" observed and can inject failures.
    #[derive(Clone, Default)]
    struct HostModel {
        inner: Rc<RefCell<HostState>>,
    }

    #[derive(Default)]
    struct HostState {
        capset_id: u32,
        contexts: Vec<u32>,
        resources: Vec<u32>,
        attached: Vec<(u32, u32)>,
        submitted: Vec<u32>,
        stream_commands: usize,
        fail_kind: u32,
        bad_fence: bool,
    }

    impl HostModel {
        fn new() -> Self {
            let model = Self::default();
            model.inner.borrow_mut().capset_id = capset::VIRGL;
            model
        }
    }

    impl ControlQueue for HostModel {
        fn submit_control(
            &mut self,
            request: &[u8],
            response: &mut [u8],
        ) -> Result<usize, VirtioGpuError> {
            let kind = read_u32(request, 0).ok_or(VirtioGpuError::MalformedResponse)?;
            let fence = read_u64_local(request, 8).ok_or(VirtioGpuError::MalformedResponse)?;
            let mut state = self.inner.borrow_mut();
            if state.fail_kind != 0 && kind == state.fail_kind {
                write_u32(response, 0, resp::ERR_INVALID_PARAMETER);
                write_u64(response, 8, fence);
                return Ok(24);
            }
            let response_kind = match kind {
                cmd::GET_CAPSET_INFO => resp::OK_CAPSET_INFO,
                cmd::GET_CAPSET => resp::OK_CAPSET,
                cmd::GET_DISPLAY_INFO => resp::OK_DISPLAY_INFO,
                _ => resp::OK_NODATA,
            };
            write_u32(response, 0, response_kind);
            let echoed = if state.bad_fence { fence.wrapping_add(1) } else { fence };
            write_u64(response, 8, echoed);
            match kind {
                cmd::GET_CAPSET_INFO => {
                    write_u32(response, 24, state.capset_id);
                    write_u32(response, 28, 2);
                    write_u32(response, 32, 512);
                }
                cmd::GET_CAPSET => {
                    for index in 0..16u32 {
                        write_u32(response, 24 + index as usize * 4, 0x1000 + index);
                    }
                    return Ok(24 + 64);
                }
                cmd::CTX_CREATE => {
                    let id = 1 + state.contexts.len() as u32;
                    state.contexts.push(id);
                }
                cmd::CTX_DESTROY => {
                    let ctx = read_u32(request, 16).unwrap_or(0);
                    state.contexts.retain(|id| *id != ctx);
                }
                cmd::RESOURCE_CREATE_3D => {
                    let id = read_u32(request, 24).unwrap_or(0);
                    state.resources.push(id);
                }
                cmd::CTX_ATTACH_RESOURCE => {
                    let ctx = read_u32(request, 16).unwrap_or(0);
                    let res = read_u32(request, 24).unwrap_or(0);
                    state.attached.push((ctx, res));
                }
                cmd::SUBMIT_3D => {
                    let size = read_u32(request, 24).unwrap_or(0) as usize;
                    state.submitted.push(size as u32);
                    // Walk the virgl stream exactly like vrend_decode: each
                    // header carries its payload length and the opcode must
                    // be known.
                    let words: Vec<u32> = (0..size / 4)
                        .map(|index| read_u32(request, 32 + index * 4).unwrap_or(0))
                        .collect();
                    let mut offset = 0;
                    while offset < words.len() {
                        let header = words[offset];
                        let opcode = (header & 0xff) as u8;
                        let length = (header >> 16) as usize;
                        assert!(opcode <= vcmd::GET_PIPE_RESOURCE_LAYOUT, "unknown opcode {opcode}");
                        assert!(offset + length < words.len(), "command overruns the stream");
                        state.stream_commands += 1;
                        offset += length + 1;
                    }
                    assert_eq!(offset, words.len());
                }
                _ => {}
            }
            Ok(24)
        }
    }

    fn read_u64_local(buffer: &[u8], offset: usize) -> Option<u64> {
        let low = read_u32(buffer, offset)? as u64;
        let high = read_u32(buffer, offset + 4)? as u64;
        Some(low | (high << 32))
    }

    fn write_u32(buffer: &mut [u8], offset: usize, value: u32) {
        buffer[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_u64(buffer: &mut [u8], offset: usize, value: u64) {
        buffer[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn features() -> GpuFeatures {
        GpuFeatures(
            (1u64 << crate::virtio_gpu::VIRTIO_F_VERSION_1)
                | (1u64 << crate::virtio_gpu::VIRTIO_GPU_F_VIRGL),
        )
    }

    fn backing() -> [MemEntry; 1] {
        [MemEntry {
            addr: 0x2000_0000,
            length: 64 * 1024 * 1024,
            padding: 0,
        }]
    }

    #[test]
    fn capset_is_queried_before_use() {
        let mut gpu = VirtioGpu3d::new(HostModel::new(), features());
        let capset = gpu.query_capset(0).unwrap();
        assert_eq!(capset.id, capset::VIRGL);
        assert_eq!(capset.max_version, 2);
        assert_eq!(capset.max_size, 512);
        assert!(gpu.virgl_negotiated());
    }

    #[test]
    fn capset_data_is_bounded_by_the_caller_slice() {
        let mut gpu = VirtioGpu3d::new(HostModel::new(), features());
        let mut small = [0u8; 8];
        assert_eq!(gpu.get_capset(capset::VIRGL, 1, &mut small), Ok(64));
        assert_eq!(small[0..4], 0x1000u32.to_le_bytes());
        let mut full = [0u8; 64];
        assert_eq!(gpu.get_capset(capset::VIRGL, 1, &mut full), Ok(64));
        assert_eq!(full[60..64], 0x100fu32.to_le_bytes());
    }

    #[test]
    fn context_and_resource_lifecycle_is_enforced() {
        let mut gpu = VirtioGpu3d::new(HostModel::new(), features());
        gpu.create_context(1, capset::VIRGL, false, "aegis64").unwrap();
        assert!(gpu.context(1).is_some());
        // Duplicate context id is refused.
        assert_eq!(
            gpu.create_context(1, capset::VIRGL, false, "again"),
            Err(VirtioGpuError::OutOfResources)
        );
        let resource = gpu
            .create_resource(
                crate::virgl::pipe::TEXTURE_2D,
                pipe_format::B8G8R8A8_UNORM,
                BIND_RENDER_TARGET_SCANOUT,
                64,
                64,
                1,
                1,
                0,
                0,
                0,
            )
            .unwrap();
        // A resource cannot be destroyed while attached.
        gpu.attach_resource(1, resource).unwrap();
        assert_eq!(gpu.destroy_resource(resource), Err(VirtioGpuError::ResourceInUse));
        gpu.detach_resource(1, resource).unwrap();
        gpu.destroy_resource(resource).unwrap();
        assert_eq!(gpu.resource(resource), None);
        gpu.destroy_context(1).unwrap();
        assert_eq!(gpu.context(1), None);
    }

    #[test]
    fn attach_requires_a_live_context_and_unique_owner() {
        let mut gpu = VirtioGpu3d::new(HostModel::new(), features());
        let resource = gpu
            .create_resource(
                2,
                pipe_format::B8G8R8A8_UNORM,
                BIND_RENDER_TARGET_SCANOUT,
                32,
                32,
                1,
                1,
                0,
                0,
                0,
            )
            .unwrap();
        assert_eq!(
            gpu.attach_resource(9, resource),
            Err(VirtioGpuError::InvalidContext)
        );
        gpu.create_context(1, capset::VIRGL, false, "one").unwrap();
        gpu.create_context(2, capset::VIRGL, false, "two").unwrap();
        gpu.attach_resource(1, resource).unwrap();
        assert_eq!(
            gpu.attach_resource(2, resource),
            Err(VirtioGpuError::ResourceInUse)
        );
    }

    #[test]
    fn submit_requires_a_context_and_reaches_the_host() {
        let host = HostModel::new();
        let model = host.clone();
        let mut gpu = VirtioGpu3d::new(host, features());
        let mut stream = CommandStream::new();
        let mut handles = HandleAllocator::new();
        crate::virgl::encode_clear(
            &mut stream,
            &mut handles,
            1,
            pipe_format::B8G8R8A8_UNORM,
            64,
            64,
            [1.0, 0.0, 0.0, 1.0],
        )
        .unwrap();
        assert_eq!(gpu.submit_3d(1, stream.words()), Err(VirtioGpuError::InvalidContext));
        gpu.create_context(1, capset::VIRGL, false, "ctx").unwrap();
        gpu.submit_3d(1, stream.words()).unwrap();
        let state = model.inner.borrow();
        assert_eq!(state.submitted, [(stream.len() * 4) as u32]);
        // surface create, framebuffer, scissor, clear, barrier, unbind, destroy
        assert_eq!(state.stream_commands, 6);
        assert_eq!(gpu.context(1).unwrap().submits, 1);
    }

    #[test]
    fn empty_or_oversized_streams_are_rejected() {
        let mut gpu = VirtioGpu3d::new(HostModel::new(), features());
        gpu.create_context(1, capset::VIRGL, false, "ctx").unwrap();
        assert_eq!(gpu.submit_3d(1, &[]), Err(VirtioGpuError::Queue));
        let oversized = vec![0u32; SUBMIT_REQUEST_MAX / 4];
        assert_eq!(
            gpu.submit_3d(1, &oversized),
            Err(VirtioGpuError::OutOfResources)
        );
    }

    #[test]
    fn transfers_are_bounded_by_the_resource() {
        let mut gpu = VirtioGpu3d::new(HostModel::new(), features());
        let resource = gpu
            .create_resource(
                2,
                pipe_format::B8G8R8A8_UNORM,
                BIND_RENDER_TARGET_SCANOUT,
                32,
                32,
                1,
                1,
                0,
                0,
                0,
            )
            .unwrap();
        let box_ = Box3d { x: 0, y: 0, z: 0, w: 8, h: 8, d: 1 };
        assert_eq!(
            gpu.transfer_from_host_3d(resource, box_, 0, 0, 0, 0),
            Err(VirtioGpuError::NotAttached)
        );
        gpu.attach_backing(resource, &backing()).unwrap();
        gpu.transfer_from_host_3d(resource, box_, 0, 0, 0, 0).unwrap();
        assert_eq!(
            gpu.transfer_to_host_3d(
                resource,
                Box3d { x: 30, y: 0, z: 0, w: 8, h: 8, d: 1 },
                0,
                0,
                0,
                0
            ),
            Err(VirtioGpuError::InvalidRect)
        );
    }

    #[test]
    fn scanout_requires_backing_and_moves_between_resources() {
        let mut gpu = VirtioGpu3d::new(HostModel::new(), features());
        let a = gpu
            .create_resource(2, 1, BIND_RENDER_TARGET_SCANOUT, 16, 16, 1, 1, 0, 0, 0)
            .unwrap();
        let b = gpu
            .create_resource(2, 1, BIND_RENDER_TARGET_SCANOUT, 16, 16, 1, 1, 0, 0, 0)
            .unwrap();
        let rect = Rect { x: 0, y: 0, width: 16, height: 16 };
        assert_eq!(gpu.set_scanout(0, a, rect), Err(VirtioGpuError::NotAttached));
        gpu.attach_backing(a, &backing()).unwrap();
        gpu.attach_backing(b, &backing()).unwrap();
        gpu.set_scanout(0, a, rect).unwrap();
        gpu.set_scanout(0, b, rect).unwrap();
        assert_eq!(gpu.resource(a).unwrap().scanout, None);
        assert_eq!(gpu.resource(b).unwrap().scanout, Some(0));
        assert_eq!(gpu.destroy_resource(b), Err(VirtioGpuError::ResourceInUse));
    }

    #[test]
    fn device_errors_and_stale_fences_propagate() {
        let host = HostModel::new();
        let model = host.clone();
        let mut gpu = VirtioGpu3d::new(host, features());
        model.inner.borrow_mut().fail_kind = cmd::CTX_CREATE;
        assert_eq!(
            gpu.create_context(1, capset::VIRGL, false, "ctx"),
            Err(VirtioGpuError::DeviceError(resp::ERR_INVALID_PARAMETER))
        );
        assert_eq!(gpu.context(1), None);
        let host = HostModel::new();
        let model = host.clone();
        let mut gpu = VirtioGpu3d::new(host, features());
        model.inner.borrow_mut().bad_fence = true;
        assert_eq!(
            gpu.create_context(1, capset::VIRGL, false, "ctx"),
            Err(VirtioGpuError::StaleFence)
        );
    }

    #[test]
    fn capset_choice_prefers_virgl2_then_virgl() {
        assert_eq!(
            choose_capset(&[
                Capset { id: capset::VIRGL, max_version: 1, max_size: 512 },
                Capset { id: capset::VIRGL2, max_version: 1, max_size: 512 },
            ]),
            Some((capset::VIRGL2, true))
        );
        assert_eq!(
            choose_capset(&[Capset { id: capset::VIRGL, max_version: 1, max_size: 512 }]),
            Some((capset::VIRGL, false))
        );
        assert_eq!(choose_capset(&[]), None);
    }

    #[test]
    fn control_queue_index_is_the_control_queue() {
        assert_eq!(VirtioGpu3d::<HostModel>::control_queue_index(), 0);
    }
}
