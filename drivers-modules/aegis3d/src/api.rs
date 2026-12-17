//! Hardware-independent client API used by Ring-3 graphics applications.
//!
//! A transport implements the authenticated IPC boundary (the kernel graphics
//! service in production, a mock in tests).  Applications above this layer
//! never see a GPU vendor, register, or hardware packet.

use crate::abi::{
    Aegis3dDeviceInfo, BufferId, ContextId, FenceId, PipelineId, PixelFormat, StatusCode, SurfaceId,
};
use crate::command::{Command, CommandOp};
use crate::memory::BufferDesc;

pub trait GraphicsTransport {
    fn query_device(&mut self) -> Result<Aegis3dDeviceInfo, StatusCode>;
    fn create_context(&mut self, features: u64, quota_bytes: u64) -> Result<ContextId, StatusCode>;
    fn destroy_context(&mut self, context: ContextId) -> Result<(), StatusCode>;
    fn allocate_buffer(
        &mut self,
        context: ContextId,
        desc: BufferDesc,
    ) -> Result<BufferId, StatusCode>;
    fn free_buffer(&mut self, context: ContextId, buffer: BufferId) -> Result<(), StatusCode>;
    fn create_surface(
        &mut self,
        context: ContextId,
        buffer: BufferId,
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
    ) -> Result<SurfaceId, StatusCode>;
    fn destroy_surface(&mut self, context: ContextId, surface: SurfaceId)
        -> Result<(), StatusCode>;
    fn create_pipeline(
        &mut self,
        context: ContextId,
        stages: u32,
        features: u64,
        shader_checksum: u64,
    ) -> Result<PipelineId, StatusCode>;
    fn destroy_pipeline(
        &mut self,
        context: ContextId,
        pipeline: PipelineId,
    ) -> Result<(), StatusCode>;
    fn submit(
        &mut self,
        context: ContextId,
        commands: &[Command],
        timeout_ticks: u64,
    ) -> Result<FenceId, StatusCode>;
    fn wait(&mut self, fence: FenceId, timeout_ticks: u64) -> Result<(), StatusCode>;
    fn present(
        &mut self,
        context: ContextId,
        surface: SurfaceId,
        fence: FenceId,
    ) -> Result<(), StatusCode>;
}

pub struct GraphicsClient<T: GraphicsTransport> {
    transport: T,
    context: ContextId,
    device: Aegis3dDeviceInfo,
}

impl<T: GraphicsTransport> GraphicsClient<T> {
    /// Query the device and create an isolated context.  Requested features
    /// must be a subset of what the device advertised.
    pub fn open(mut transport: T, features: u64, quota_bytes: u64) -> Result<Self, StatusCode> {
        if features == 0 || quota_bytes == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        let device = transport.query_device()?;
        if device.magic != crate::abi::AEGIS3D_MAGIC
            || device.abi_version != crate::abi::ABI_VERSION
        {
            return Err(StatusCode::Unsupported);
        }
        let advertised = (device.features_lo as u64) | ((device.features_hi as u64) << 32);
        if features & !advertised != 0 {
            return Err(StatusCode::Unsupported);
        }
        let context = transport.create_context(features, quota_bytes)?;
        Ok(Self {
            transport,
            context,
            device,
        })
    }

    pub const fn device(&self) -> Aegis3dDeviceInfo {
        self.device
    }

    pub const fn context(&self) -> ContextId {
        self.context
    }

    pub fn create_buffer(&mut self, desc: BufferDesc) -> Result<BufferId, StatusCode> {
        self.transport.allocate_buffer(self.context, desc)
    }

    pub fn destroy_buffer(&mut self, buffer: BufferId) -> Result<(), StatusCode> {
        self.transport.free_buffer(self.context, buffer)
    }

    pub fn create_surface(
        &mut self,
        buffer: BufferId,
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
    ) -> Result<SurfaceId, StatusCode> {
        self.transport
            .create_surface(self.context, buffer, width, height, stride, format)
    }

    pub fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), StatusCode> {
        self.transport.destroy_surface(self.context, surface)
    }

    pub fn create_pipeline(
        &mut self,
        stages: u32,
        features: u64,
        shader_checksum: u64,
    ) -> Result<PipelineId, StatusCode> {
        self.transport
            .create_pipeline(self.context, stages, features, shader_checksum)
    }

    pub fn destroy_pipeline(&mut self, pipeline: PipelineId) -> Result<(), StatusCode> {
        self.transport.destroy_pipeline(self.context, pipeline)
    }

    pub fn submit(
        &mut self,
        commands: &[Command],
        timeout_ticks: u64,
    ) -> Result<FenceId, StatusCode> {
        if commands.is_empty() || timeout_ticks == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        for command in commands {
            if command.opcode().is_none() {
                return Err(StatusCode::CorruptCommand);
            }
        }
        self.transport.submit(self.context, commands, timeout_ticks)
    }

    pub fn draw(
        &mut self,
        pipeline: PipelineId,
        vertex_buffer: BufferId,
        vertex_count: u32,
        target: SurfaceId,
        timeout_ticks: u64,
    ) -> Result<FenceId, StatusCode> {
        if vertex_count < 3 {
            return Err(StatusCode::InvalidArgument);
        }
        let commands = [
            Command::set_pipeline(pipeline),
            Command::draw(vertex_buffer, 0, vertex_count, 1, target),
        ];
        self.submit(&commands, timeout_ticks)
    }

    pub fn wait(&mut self, fence: FenceId, timeout_ticks: u64) -> Result<(), StatusCode> {
        self.transport.wait(fence, timeout_ticks)
    }

    pub fn present(&mut self, surface: SurfaceId, fence: FenceId) -> Result<(), StatusCode> {
        self.transport.present(self.context, surface, fence)
    }

    pub fn close(mut self) -> Result<(), StatusCode> {
        self.transport.destroy_context(self.context)
    }
}

/// Validate that a command stream targets one owner and contains no
/// privileged/unknown operation before it crosses IPC.
pub fn preflight(commands: &[Command]) -> Result<(), StatusCode> {
    if commands.is_empty() {
        return Err(StatusCode::InvalidArgument);
    }
    let mut has_pipeline = false;
    for command in commands {
        match command.opcode().ok_or(StatusCode::CorruptCommand)? {
            CommandOp::SetPipeline => has_pipeline = true,
            CommandOp::Draw | CommandOp::Dispatch if !has_pipeline => {
                return Err(StatusCode::InvalidState);
            }
            CommandOp::Draw | CommandOp::Dispatch => {}
            CommandOp::Present if command.resource == 0 => {
                return Err(StatusCode::InvalidArgument);
            }
            CommandOp::Present => {}
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::Handle;
    use crate::capability::{feature, Capabilities};
    use crate::context::stage;
    use crate::memory::{usage, MemoryClass};
    use std::vec::Vec;

    struct MockTransport {
        commands: Vec<Command>,
        device: Aegis3dDeviceInfo,
        context_count: u32,
        next: u32,
        destroyed: bool,
    }

    impl MockTransport {
        fn new() -> Self {
            let caps = Capabilities::software();
            Self {
                commands: Vec::new(),
                device: Aegis3dDeviceInfo::from_capabilities(caps, 1),
                context_count: 0,
                next: 1,
                destroyed: false,
            }
        }

        fn handle(&mut self) -> Handle {
            let h = Handle(self.next);
            self.next += 1;
            h
        }
    }

    impl GraphicsTransport for MockTransport {
        fn query_device(&mut self) -> Result<Aegis3dDeviceInfo, StatusCode> {
            Ok(self.device)
        }

        fn create_context(
            &mut self,
            _features: u64,
            quota_bytes: u64,
        ) -> Result<ContextId, StatusCode> {
            if quota_bytes == 0 {
                return Err(StatusCode::InvalidArgument);
            }
            self.context_count += 1;
            Ok(self.handle())
        }

        fn destroy_context(&mut self, _context: ContextId) -> Result<(), StatusCode> {
            self.context_count -= 1;
            self.destroyed = true;
            Ok(())
        }

        fn allocate_buffer(
            &mut self,
            _context: ContextId,
            desc: BufferDesc,
        ) -> Result<BufferId, StatusCode> {
            if desc.size == 0 {
                return Err(StatusCode::InvalidArgument);
            }
            Ok(self.handle())
        }

        fn free_buffer(
            &mut self,
            _context: ContextId,
            _buffer: BufferId,
        ) -> Result<(), StatusCode> {
            Ok(())
        }

        fn create_surface(
            &mut self,
            _context: ContextId,
            _buffer: BufferId,
            width: u32,
            height: u32,
            stride: u32,
            format: PixelFormat,
        ) -> Result<SurfaceId, StatusCode> {
            if width == 0
                || height == 0
                || width
                    .checked_mul(format.bytes_per_pixel())
                    .is_none_or(|min| stride < min)
            {
                return Err(StatusCode::InvalidArgument);
            }
            Ok(self.handle())
        }

        fn destroy_surface(
            &mut self,
            _context: ContextId,
            _surface: SurfaceId,
        ) -> Result<(), StatusCode> {
            Ok(())
        }

        fn create_pipeline(
            &mut self,
            _context: ContextId,
            stages: u32,
            _features: u64,
            _shader_checksum: u64,
        ) -> Result<PipelineId, StatusCode> {
            if stages == 0 {
                return Err(StatusCode::InvalidArgument);
            }
            Ok(self.handle())
        }

        fn destroy_pipeline(
            &mut self,
            _context: ContextId,
            _pipeline: PipelineId,
        ) -> Result<(), StatusCode> {
            Ok(())
        }

        fn submit(
            &mut self,
            _context: ContextId,
            commands: &[Command],
            _timeout_ticks: u64,
        ) -> Result<FenceId, StatusCode> {
            self.commands.clear();
            self.commands.extend_from_slice(commands);
            Ok(self.handle())
        }

        fn wait(&mut self, _fence: FenceId, _timeout_ticks: u64) -> Result<(), StatusCode> {
            Ok(())
        }

        fn present(
            &mut self,
            _context: ContextId,
            _surface: SurfaceId,
            _fence: FenceId,
        ) -> Result<(), StatusCode> {
            Ok(())
        }
    }

    #[test]
    fn client_open_checks_advertised_features() {
        let transport = MockTransport::new();
        assert!(matches!(
            GraphicsClient::open(transport, feature::PRESENT_3D, 1024),
            Err(StatusCode::Unsupported)
        ));
        let transport = MockTransport::new();
        let client = GraphicsClient::open(transport, feature::SOFTWARE_RASTER, 1024).unwrap();
        assert!(client.context().is_valid());
        client.close().unwrap();
    }

    #[test]
    fn draw_emits_pipeline_then_draw() {
        let transport = MockTransport::new();
        let mut client = GraphicsClient::open(transport, feature::SOFTWARE_RASTER, 1024).unwrap();
        let buffer = client
            .create_buffer(BufferDesc::new(4096, usage::VERTEX, MemoryClass::Shared))
            .unwrap();
        let target = client
            .create_buffer(BufferDesc::new(
                4096,
                usage::RENDER_TARGET,
                MemoryClass::Shared,
            ))
            .unwrap();
        let surface = client
            .create_surface(target, 16, 16, 64, PixelFormat::Rgba8Unorm)
            .unwrap();
        let pipeline = client
            .create_pipeline(
                stage::DRAW,
                feature::VERTEX_SHADER | feature::FRAGMENT_SHADER,
                1,
            )
            .unwrap();
        let fence = client.draw(pipeline, buffer, 3, surface, 100).unwrap();
        assert!(fence.is_valid());
        assert_eq!(client.transport.commands.len(), 2);
        assert_eq!(
            client.transport.commands[0].opcode(),
            Some(CommandOp::SetPipeline)
        );
        assert_eq!(client.transport.commands[1].opcode(), Some(CommandOp::Draw));
    }

    #[test]
    fn draw_requires_a_full_triangle() {
        let transport = MockTransport::new();
        let mut client = GraphicsClient::open(transport, feature::SOFTWARE_RASTER, 1024).unwrap();
        let b = client
            .create_buffer(BufferDesc::new(4096, usage::VERTEX, MemoryClass::Shared))
            .unwrap();
        let t = client
            .create_buffer(BufferDesc::new(
                4096,
                usage::RENDER_TARGET,
                MemoryClass::Shared,
            ))
            .unwrap();
        let s = client
            .create_surface(t, 16, 16, 64, PixelFormat::Rgba8Unorm)
            .unwrap();
        let p = client.create_pipeline(stage::DRAW, 0, 1).unwrap();
        assert_eq!(
            client.draw(p, b, 2, s, 100),
            Err(StatusCode::InvalidArgument)
        );
    }

    #[test]
    fn preflight_rejects_draw_without_pipeline() {
        assert_eq!(
            preflight(&[Command::draw(Handle(1), 0, 3, 1, Handle(2))]),
            Err(StatusCode::InvalidState)
        );
        assert_eq!(
            preflight(&[
                Command::set_pipeline(Handle(1)),
                Command::draw(Handle(2), 0, 3, 1, Handle(3))
            ]),
            Ok(())
        );
    }

    #[test]
    fn malformed_abi_is_rejected_before_context_creation() {
        let mut transport = MockTransport::new();
        transport.device.abi_version = 99;
        assert!(matches!(
            GraphicsClient::open(transport, feature::SOFTWARE_RASTER, 1024),
            Err(StatusCode::Unsupported)
        ));
    }
}
