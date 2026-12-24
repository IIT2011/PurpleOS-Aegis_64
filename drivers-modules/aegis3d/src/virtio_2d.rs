//! Virtio-GPU 2D driver logic above a control-queue transport.
//!
//! The transport owns PCI/MMIO/DMA details.  This layer encodes the
//! specification's control commands, tracks resource lifetime and scans out
//! only resources that the caller has actually attached.  It never claims a
//! 3D context; Virgl requires a separate negotiated feature and submit path.

use crate::virtio_gpu::{
    cmd, format, resp, DisplayMode, GpuFeatures, MemEntry, Rect, CONTROL_QUEUE,
};

pub const MAX_RESOURCES: usize = 16;
pub const MAX_SCANOUTS: usize = 4;
pub const CONTROL_REQUEST_MAX: usize = 512;
pub const CONTROL_RESPONSE_MAX: usize = 512;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VirtioGpuError {
    Queue,
    MalformedResponse,
    UnexpectedResponse(u32),
    DeviceError(u32),
    InvalidResource,
    InvalidContext,
    ResourceInUse,
    AlreadyAttached,
    NotAttached,
    DisplayUnavailable,
    OutOfResources,
    InvalidRect,
    InvalidBacking,
    StaleFence,
}

/// A control queue implementation.  `request` and `response` are exact byte
/// slices in the virtual queue's DMA-visible buffers.
pub trait ControlQueue {
    fn submit_control(
        &mut self,
        request: &[u8],
        response: &mut [u8],
    ) -> Result<usize, VirtioGpuError>;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Resource {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub attached: bool,
    pub scanout: Option<u32>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DisplayInfo {
    pub modes: [DisplayMode; MAX_SCANOUTS],
    pub enabled: u8,
}

impl Default for DisplayInfo {
    fn default() -> Self {
        Self {
            modes: [DisplayMode::default(); MAX_SCANOUTS],
            enabled: 0,
        }
    }
}

pub struct VirtioGpu2d<Q: ControlQueue> {
    queue: Q,
    features: GpuFeatures,
    display: DisplayInfo,
    resources: [Option<Resource>; MAX_RESOURCES],
    /// Total bytes attached behind each resource slot, parallel to
    /// `resources`.  Kept separate so the public `Resource` shape is stable.
    backing_bytes: [u64; MAX_RESOURCES],
    next_resource: u32,
    next_fence: u64,
}

impl<Q: ControlQueue> VirtioGpu2d<Q> {
    pub fn new(queue: Q, features: GpuFeatures) -> Self {
        Self {
            queue,
            features,
            display: DisplayInfo::default(),
            resources: [None; MAX_RESOURCES],
            backing_bytes: [0; MAX_RESOURCES],
            next_resource: 1,
            next_fence: 1,
        }
    }

    pub const fn features(&self) -> GpuFeatures {
        self.features
    }

    pub const fn display(&self) -> DisplayInfo {
        self.display
    }

    pub const fn is_3d(&self) -> bool {
        self.features.supports_3d()
    }

    pub fn resource(&self, id: u32) -> Option<Resource> {
        self.resources
            .iter()
            .flatten()
            .find(|r| r.id == id)
            .copied()
    }

    fn fence(&mut self) -> u64 {
        let fence = self.next_fence;
        self.next_fence = self.next_fence.saturating_add(1);
        fence
    }

    fn submit(
        &mut self,
        request: &[u8],
        response: &mut [u8],
        expected: u32,
        fence: u64,
    ) -> Result<usize, VirtioGpuError> {
        for byte in response.iter_mut() {
            *byte = 0;
        }
        let len = self.queue.submit_control(request, response)?;
        if len < 24 || len > response.len() {
            return Err(VirtioGpuError::MalformedResponse);
        }
        let kind = read_u32(response, 0).ok_or(VirtioGpuError::MalformedResponse)?;
        let response_fence = read_u64(response, 8).ok_or(VirtioGpuError::MalformedResponse)?;
        if response_fence != fence {
            return Err(VirtioGpuError::StaleFence);
        }
        if kind == expected {
            return Ok(len);
        }
        if (resp::ERR_UNSPEC..=0x12ff).contains(&kind) {
            return Err(VirtioGpuError::DeviceError(kind));
        }
        Err(VirtioGpuError::UnexpectedResponse(kind))
    }

    pub fn probe_display(&mut self) -> Result<DisplayInfo, VirtioGpuError> {
        let fence = self.fence();
        let mut request = [0u8; CONTROL_REQUEST_MAX];
        let mut enc = Encoder::new(&mut request);
        enc.header(cmd::GET_DISPLAY_INFO, 0, fence, 0);
        let request_len = enc.finish()?;
        let mut response = [0u8; CONTROL_RESPONSE_MAX];
        let len = self.submit(
            &request[..request_len],
            &mut response,
            resp::OK_DISPLAY_INFO,
            fence,
        )?;
        if len < 24 + 16 * 24 {
            return Err(VirtioGpuError::MalformedResponse);
        }
        let mut info = DisplayInfo::default();
        for index in 0..16 {
            let base = 24 + index * 24;
            let mode = DisplayMode {
                r: Rect {
                    x: read_u32(&response, base).ok_or(VirtioGpuError::MalformedResponse)?,
                    y: read_u32(&response, base + 4).ok_or(VirtioGpuError::MalformedResponse)?,
                    width: read_u32(&response, base + 8)
                        .ok_or(VirtioGpuError::MalformedResponse)?,
                    height: read_u32(&response, base + 12)
                        .ok_or(VirtioGpuError::MalformedResponse)?,
                },
                enabled: read_u32(&response, base + 16).ok_or(VirtioGpuError::MalformedResponse)?,
                flags: read_u32(&response, base + 20).ok_or(VirtioGpuError::MalformedResponse)?,
            };
            if index < MAX_SCANOUTS {
                info.modes[index] = mode;
            }
            if mode.enabled != 0 && mode.r.width != 0 && mode.r.height != 0 {
                info.enabled = info.enabled.saturating_add(1);
            }
        }
        if info.enabled == 0 {
            return Err(VirtioGpuError::DisplayUnavailable);
        }
        self.display = info;
        Ok(info)
    }

    pub fn create_resource(
        &mut self,
        width: u32,
        height: u32,
        pixel_format: u32,
    ) -> Result<u32, VirtioGpuError> {
        if width == 0
            || height == 0
            || !matches!(
                pixel_format,
                format::B8G8R8A8_UNORM | format::B8G8R8X8_UNORM
            )
        {
            return Err(VirtioGpuError::InvalidRect);
        }
        let slot = self
            .resources
            .iter()
            .position(|r| r.is_none())
            .ok_or(VirtioGpuError::OutOfResources)?;
        let id = self.allocate_resource_id()?;
        let fence = self.fence();
        let mut request = [0u8; CONTROL_REQUEST_MAX];
        let mut enc = Encoder::new(&mut request);
        enc.header(cmd::RESOURCE_CREATE_2D, 0, fence, 0);
        enc.u32(id);
        enc.u32(pixel_format);
        enc.u32(width);
        enc.u32(height);
        let request_len = enc.finish()?;
        let mut response = [0u8; CONTROL_RESPONSE_MAX];
        self.submit(
            &request[..request_len],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        self.resources[slot] = Some(Resource {
            id,
            width,
            height,
            format: pixel_format,
            attached: false,
            scanout: None,
        });
        Ok(id)
    }

    pub fn attach_backing(
        &mut self,
        resource_id: u32,
        entries: &[MemEntry],
    ) -> Result<(), VirtioGpuError> {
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
        let slot = self.resource_slot(resource_id)?;
        let resource = self.resources[slot].ok_or(VirtioGpuError::InvalidResource)?;
        if resource.attached {
            return Err(VirtioGpuError::AlreadyAttached);
        }
        let fence = self.fence();
        let mut request = [0u8; CONTROL_REQUEST_MAX];
        let mut enc = Encoder::new(&mut request);
        enc.header(cmd::RESOURCE_ATTACH_BACKING, 0, fence, 0);
        enc.u32(resource_id);
        enc.u32(entries.len() as u32);
        for entry in entries {
            enc.u64(entry.addr);
            enc.u32(entry.length);
            enc.u32(0);
        }
        let request_len = enc.finish()?;
        let mut response = [0u8; CONTROL_RESPONSE_MAX];
        self.submit(
            &request[..request_len],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        self.resources[slot]
            .as_mut()
            .ok_or(VirtioGpuError::InvalidResource)?
            .attached = true;
        self.backing_bytes[slot] = total;
        Ok(())
    }

    pub fn set_scanout(
        &mut self,
        scanout_id: u32,
        resource_id: u32,
        rect: Rect,
    ) -> Result<(), VirtioGpuError> {
        if scanout_id as usize >= MAX_SCANOUTS {
            return Err(VirtioGpuError::InvalidRect);
        }
        let slot = self.resource_slot(resource_id)?;
        let resource = self.resources[slot].ok_or(VirtioGpuError::InvalidResource)?;
        if !resource.attached {
            return Err(VirtioGpuError::NotAttached);
        }
        self.check_rect(resource, rect)?;
        let fence = self.fence();
        let mut request = [0u8; CONTROL_REQUEST_MAX];
        let mut enc = Encoder::new(&mut request);
        enc.header(cmd::SET_SCANOUT, 0, fence, 0);
        enc.rect(rect);
        enc.u32(scanout_id);
        enc.u32(resource_id);
        let request_len = enc.finish()?;
        let mut response = [0u8; CONTROL_RESPONSE_MAX];
        self.submit(
            &request[..request_len],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        for entry in self.resources.iter_mut().flatten() {
            if entry.id != resource_id && entry.scanout == Some(scanout_id) {
                entry.scanout = None;
            }
        }
        if let Some(entry) = self.resources[slot].as_mut() {
            entry.scanout = Some(scanout_id);
        }
        Ok(())
    }

    pub fn transfer_to_host(
        &mut self,
        resource_id: u32,
        rect: Rect,
        offset: u64,
    ) -> Result<(), VirtioGpuError> {
        let resource = self.attached_resource(resource_id)?;
        self.check_rect(resource, rect)?;
        let slot = self.resource_slot(resource_id)?;
        let bytes = (rect.width as u64)
            .checked_mul(rect.height as u64)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(VirtioGpuError::InvalidRect)?;
        let end = offset
            .checked_add(bytes)
            .ok_or(VirtioGpuError::InvalidBacking)?;
        if end > self.backing_bytes[slot] {
            return Err(VirtioGpuError::InvalidBacking);
        }
        let fence = self.fence();
        let mut request = [0u8; CONTROL_REQUEST_MAX];
        let mut enc = Encoder::new(&mut request);
        enc.header(cmd::TRANSFER_TO_HOST_2D, 0, fence, 0);
        enc.rect(rect);
        enc.u64(offset);
        enc.u32(resource_id);
        enc.u32(0);
        let request_len = enc.finish()?;
        let mut response = [0u8; CONTROL_RESPONSE_MAX];
        self.submit(
            &request[..request_len],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        Ok(())
    }

    pub fn flush(&mut self, resource_id: u32, rect: Rect) -> Result<(), VirtioGpuError> {
        let resource = self.attached_resource(resource_id)?;
        self.check_rect(resource, rect)?;
        let fence = self.fence();
        let mut request = [0u8; CONTROL_REQUEST_MAX];
        let mut enc = Encoder::new(&mut request);
        enc.header(cmd::RESOURCE_FLUSH, 0, fence, 0);
        enc.rect(rect);
        enc.u32(resource_id);
        enc.u32(0);
        let request_len = enc.finish()?;
        let mut response = [0u8; CONTROL_RESPONSE_MAX];
        self.submit(
            &request[..request_len],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        Ok(())
    }

    pub fn destroy_resource(&mut self, resource_id: u32) -> Result<(), VirtioGpuError> {
        let slot = self.resource_slot(resource_id)?;
        let resource = self.resources[slot].ok_or(VirtioGpuError::InvalidResource)?;
        if resource.scanout.is_some() {
            return Err(VirtioGpuError::ResourceInUse);
        }
        let fence = self.fence();
        let mut request = [0u8; CONTROL_REQUEST_MAX];
        let mut enc = Encoder::new(&mut request);
        enc.header(cmd::RESOURCE_UNREF, 0, fence, 0);
        enc.u32(resource_id);
        enc.u32(0);
        let request_len = enc.finish()?;
        let mut response = [0u8; CONTROL_RESPONSE_MAX];
        self.submit(
            &request[..request_len],
            &mut response,
            resp::OK_NODATA,
            fence,
        )?;
        self.resources[slot] = None;
        self.backing_bytes[slot] = 0;
        Ok(())
    }

    fn resource_slot(&self, id: u32) -> Result<usize, VirtioGpuError> {
        if id == 0 {
            return Err(VirtioGpuError::InvalidResource);
        }
        self.resources
            .iter()
            .position(|r| r.is_some_and(|r| r.id == id))
            .ok_or(VirtioGpuError::InvalidResource)
    }

    fn attached_resource(&self, id: u32) -> Result<Resource, VirtioGpuError> {
        let slot = self.resource_slot(id)?;
        let resource = self.resources[slot].ok_or(VirtioGpuError::InvalidResource)?;
        if !resource.attached {
            return Err(VirtioGpuError::NotAttached);
        }
        Ok(resource)
    }

    fn check_rect(&self, resource: Resource, rect: Rect) -> Result<(), VirtioGpuError> {
        if rect.width == 0 || rect.height == 0 {
            return Err(VirtioGpuError::InvalidRect);
        }
        if rect
            .x
            .checked_add(rect.width)
            .is_none_or(|x| x > resource.width)
            || rect
                .y
                .checked_add(rect.height)
                .is_none_or(|y| y > resource.height)
        {
            return Err(VirtioGpuError::InvalidRect);
        }
        Ok(())
    }

    pub fn queue_mut(&mut self) -> &mut Q {
        &mut self.queue
    }

    /// Next resource id this layer will allocate.
    pub const fn next_resource_id(&self) -> u32 {
        self.next_resource
    }

    /// Reserve the id range below `next` for another layer of the device.
    pub(crate) fn reserve_resource_ids(&mut self, next: u32) {
        if next > self.next_resource {
            self.next_resource = next;
        }
    }

    /// Allocate one id from the shared device-wide resource id space.
    pub(crate) fn allocate_resource_id(&mut self) -> Result<u32, VirtioGpuError> {
        let id = self.next_resource;
        self.next_resource = self
            .next_resource
            .checked_add(1)
            .ok_or(VirtioGpuError::OutOfResources)?;
        Ok(id)
    }

    /// Submit an arbitrary control request through this queue's transport.
    /// Used by the 3D layer, which shares the same control queue.
    pub(crate) fn submit_control_raw(
        &mut self,
        request: &[u8],
        response: &mut [u8],
        expected: u32,
        fence: u64,
    ) -> Result<usize, VirtioGpuError> {
        self.submit(request, response, expected, fence)
    }

    /// Allocate the next control-queue fence.
    pub(crate) fn next_fence(&mut self) -> u64 {
        self.fence()
    }
}

struct Encoder<'a> {
    buffer: &'a mut [u8],
    len: usize,
    overflow: bool,
}

impl<'a> Encoder<'a> {
    fn new(buffer: &'a mut [u8]) -> Self {
        Self {
            buffer,
            len: 0,
            overflow: false,
        }
    }

    /// Length of the encoded request, or an error if any write did not fit.
    fn finish(&self) -> Result<usize, VirtioGpuError> {
        if self.overflow {
            Err(VirtioGpuError::OutOfResources)
        } else {
            Ok(self.len)
        }
    }

    fn bytes(&mut self, value: &[u8]) {
        let Some(end) = self.len.checked_add(value.len()) else {
            self.overflow = true;
            return;
        };
        if end > self.buffer.len() {
            self.overflow = true;
            return;
        }
        self.buffer[self.len..end].copy_from_slice(value);
        self.len = end;
    }

    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    fn header(&mut self, kind: u32, flags: u32, fence: u64, ctx: u32) {
        // A nonzero fence is only echoed by the device when the FENCE flag
        // is set (Virtio-GPU control header flags bit 0).
        let flags = flags | if fence != 0 { 1 } else { 0 };
        self.u32(kind);
        self.u32(flags);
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

fn read_u64(buffer: &[u8], offset: usize) -> Option<u64> {
    let bytes = buffer.get(offset..offset + 8)?;
    Some(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

/// Queue index is part of the transport contract even though this logic layer
/// only uses the control queue.
pub const fn control_queue_index() -> u16 {
    CONTROL_QUEUE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virtio_gpu::{format, resp};

    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    enum Mode {
        Success,
        DeviceError,
        BadFence,
        BadKind,
    }

    struct MockQueue {
        mode: Mode,
        last_request: [u8; CONTROL_REQUEST_MAX],
        request_len: usize,
    }

    impl MockQueue {
        fn new() -> Self {
            Self {
                mode: Mode::Success,
                last_request: [0; CONTROL_REQUEST_MAX],
                request_len: 0,
            }
        }

        fn request_type(&self) -> u32 {
            read_u32(&self.last_request, 0).unwrap_or(0)
        }
    }

    impl ControlQueue for MockQueue {
        fn submit_control(
            &mut self,
            request: &[u8],
            response: &mut [u8],
        ) -> Result<usize, VirtioGpuError> {
            self.last_request[..request.len()].copy_from_slice(request);
            self.request_len = request.len();
            let kind = read_u32(request, 0).ok_or(VirtioGpuError::MalformedResponse)?;
            let fence = read_u64(request, 8).ok_or(VirtioGpuError::MalformedResponse)?;
            let response_kind = match self.mode {
                Mode::DeviceError => resp::ERR_INVALID_PARAMETER,
                Mode::BadKind => 0xdead,
                _ => match kind {
                    cmd::GET_DISPLAY_INFO => resp::OK_DISPLAY_INFO,
                    _ => resp::OK_NODATA,
                },
            };
            response[0..4].copy_from_slice(&response_kind.to_le_bytes());
            let response_fence = if self.mode == Mode::BadFence {
                fence.wrapping_add(1)
            } else {
                fence
            };
            response[8..16].copy_from_slice(&response_fence.to_le_bytes());
            if kind == cmd::GET_DISPLAY_INFO && self.mode == Mode::Success {
                let base = 24;
                response[base + 8..base + 12].copy_from_slice(&640u32.to_le_bytes());
                response[base + 12..base + 16].copy_from_slice(&480u32.to_le_bytes());
                response[base + 16..base + 20].copy_from_slice(&1u32.to_le_bytes());
                Ok(24 + 16 * 24)
            } else {
                Ok(24)
            }
        }
    }

    fn driver() -> VirtioGpu2d<MockQueue> {
        VirtioGpu2d::new(MockQueue::new(), GpuFeatures(0))
    }

    fn backing() -> [MemEntry; 1] {
        [MemEntry {
            addr: 0x1000_0000,
            length: 640 * 480 * 4,
            padding: 0,
        }]
    }

    #[test]
    fn display_probe_decodes_enabled_mode() {
        let mut d = driver();
        let info = d.probe_display().unwrap();
        assert_eq!(info.enabled, 1);
        assert_eq!(info.modes[0].r.width, 640);
        assert_eq!(info.modes[0].r.height, 480);
        assert_eq!(d.queue_mut().request_type(), cmd::GET_DISPLAY_INFO);
    }

    #[test]
    fn resource_lifecycle_requires_backing_and_bounds() {
        let mut d = driver();
        let id = d.create_resource(640, 480, format::B8G8R8A8_UNORM).unwrap();
        assert_eq!(
            d.set_scanout(
                0,
                id,
                Rect {
                    x: 0,
                    y: 0,
                    width: 640,
                    height: 480
                }
            ),
            Err(VirtioGpuError::NotAttached)
        );
        d.attach_backing(id, &backing()).unwrap();
        assert_eq!(
            d.attach_backing(id, &backing()),
            Err(VirtioGpuError::AlreadyAttached)
        );
        assert_eq!(
            d.transfer_to_host(
                id,
                Rect {
                    x: 600,
                    y: 0,
                    width: 100,
                    height: 10
                },
                0
            ),
            Err(VirtioGpuError::InvalidRect)
        );
        d.set_scanout(
            0,
            id,
            Rect {
                x: 0,
                y: 0,
                width: 640,
                height: 480,
            },
        )
        .unwrap();
        assert_eq!(d.resource(id).unwrap().scanout, Some(0));
        assert_eq!(d.destroy_resource(id), Err(VirtioGpuError::ResourceInUse));
    }

    #[test]
    fn transfer_and_flush_encode_the_expected_command() {
        let mut d = driver();
        let id = d.create_resource(32, 32, format::B8G8R8X8_UNORM).unwrap();
        d.attach_backing(
            id,
            &[MemEntry {
                addr: 0x2000_0000,
                length: 4096,
                padding: 0,
            }],
        )
        .unwrap();
        let rect = Rect {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        };
        d.transfer_to_host(id, rect, 0).unwrap();
        assert_eq!(d.queue_mut().request_type(), cmd::TRANSFER_TO_HOST_2D);
        assert_eq!(d.queue_mut().request_len, 56);
        d.flush(id, rect).unwrap();
        assert_eq!(d.queue_mut().request_type(), cmd::RESOURCE_FLUSH);
        assert_eq!(d.queue_mut().request_len, 48);
    }

    #[test]
    fn invalid_backing_is_rejected_before_the_queue() {
        let mut d = driver();
        let id = d.create_resource(16, 16, format::B8G8R8A8_UNORM).unwrap();
        assert_eq!(
            d.attach_backing(id, &[]),
            Err(VirtioGpuError::InvalidBacking)
        );
        assert_eq!(
            d.attach_backing(
                id,
                &[MemEntry {
                    addr: u64::MAX,
                    length: 4096,
                    padding: 0
                }]
            ),
            Err(VirtioGpuError::InvalidBacking)
        );
        assert_eq!(
            d.attach_backing(
                id,
                &[MemEntry {
                    addr: 0x1000,
                    length: 0,
                    padding: 0
                }]
            ),
            Err(VirtioGpuError::InvalidBacking)
        );
    }

    #[test]
    fn device_errors_are_not_converted_to_success() {
        let mut d = driver();
        d.queue.mode = Mode::DeviceError;
        assert_eq!(
            d.create_resource(16, 16, format::B8G8R8A8_UNORM),
            Err(VirtioGpuError::DeviceError(resp::ERR_INVALID_PARAMETER))
        );
        assert_eq!(d.resource(1), None);
    }

    #[test]
    fn stale_fence_and_unexpected_response_are_rejected() {
        let mut d = driver();
        d.queue.mode = Mode::BadFence;
        assert_eq!(
            d.create_resource(16, 16, format::B8G8R8A8_UNORM),
            Err(VirtioGpuError::StaleFence)
        );
        d.queue.mode = Mode::BadKind;
        assert_eq!(
            d.create_resource(16, 16, format::B8G8R8A8_UNORM),
            Err(VirtioGpuError::UnexpectedResponse(0xdead))
        );
    }

    #[test]
    fn virgl_feature_does_not_make_the_2d_api_3d() {
        let d = VirtioGpu2d::new(
            MockQueue::new(),
            GpuFeatures(1u64 << crate::virtio_gpu::VIRTIO_F_VERSION_1),
        );
        assert!(!d.is_3d());
        let d = VirtioGpu2d::new(
            MockQueue::new(),
            GpuFeatures(
                (1u64 << crate::virtio_gpu::VIRTIO_F_VERSION_1)
                    | (1u64 << crate::virtio_gpu::VIRTIO_GPU_F_VIRGL),
            ),
        );
        assert!(d.is_3d());
        // The 2D API remains 2D even when the device can support Virgl.
        assert_eq!(d.resource(1), None);
    }

    #[test]
    fn scanout_moves_between_resources() {
        let mut d = driver();
        let a = d.create_resource(32, 32, format::B8G8R8A8_UNORM).unwrap();
        let b = d.create_resource(32, 32, format::B8G8R8A8_UNORM).unwrap();
        d.attach_backing(
            a,
            &[MemEntry {
                addr: 0x1000,
                length: 4096,
                padding: 0,
            }],
        )
        .unwrap();
        d.attach_backing(
            b,
            &[MemEntry {
                addr: 0x2000,
                length: 4096,
                padding: 0,
            }],
        )
        .unwrap();
        let rect = Rect {
            x: 0,
            y: 0,
            width: 32,
            height: 32,
        };
        d.set_scanout(0, a, rect).unwrap();
        d.set_scanout(0, b, rect).unwrap();
        assert_eq!(d.resource(a).unwrap().scanout, None);
        assert_eq!(d.resource(b).unwrap().scanout, Some(0));
    }

    #[test]
    fn resource_ids_are_not_reused() {
        let mut d = driver();
        let a = d.create_resource(16, 16, format::B8G8R8A8_UNORM).unwrap();
        d.destroy_resource(a).unwrap();
        let b = d.create_resource(16, 16, format::B8G8R8A8_UNORM).unwrap();
        assert_ne!(a, b);
        assert_eq!(d.resource(a), None);
    }
}
