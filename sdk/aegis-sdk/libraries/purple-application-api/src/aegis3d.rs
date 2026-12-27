//! Ring-3 Aegis3D transport over native GPU syscall `0x1008`.
//!
//! The kernel owns validation, memory and device access. This module only
//! marshals typed requests; on host targets it fails closed with
//! `Unsupported` instead of pretending a GPU exists.

use aegis3d::abi::{
    opcode, Aegis3dDeviceInfo, Aegis3dSurfaceRequest, BufferId, ContextId, FenceId, Handle,
    PipelineId, PixelFormat, StatusCode, SurfaceId,
};
use aegis3d::api::GraphicsTransport;
use aegis3d::command::{Command, CommandOp};
use aegis3d::memory::BufferDesc;

use crate::AbiError;

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
const AEGIS3D_SYSCALL: u64 = 0x1008;

#[derive(Copy, Clone, Debug, Default)]
pub struct SyscallTransport {
    last_context: u32,
}

fn map_errno(errno: i64) -> StatusCode {
    match -errno {
        1 => StatusCode::PermissionDenied,    // EPERM
        11 => StatusCode::Busy,               // EAGAIN
        12 => StatusCode::OutOfMemory,        // ENOMEM
        14 => StatusCode::InvalidArgument,    // EFAULT
        16 => StatusCode::Busy,               // EBUSY
        19 => StatusCode::BackendUnavailable, // ENODEV
        22 => StatusCode::InvalidArgument,    // EINVAL
        28 => StatusCode::QuotaExceeded,      // ENOSPC
        75 => StatusCode::OutOfRange,         // EOVERFLOW
        95 => StatusCode::Unsupported,        // EOPNOTSUPP
        _ => StatusCode::Unsupported,
    }
}

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
fn call6(operation: u32, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64) -> Result<i64, StatusCode> {
    let result = crate::raw_syscall6(AEGIS3D_SYSCALL, operation as u64, a2, a3, a4, a5, a6);
    if result < 0 {
        Err(map_errno(result))
    } else {
        Ok(result)
    }
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
fn call6(
    _operation: u32,
    _a2: u64,
    _a3: u64,
    _a4: u64,
    _a5: u64,
    _a6: u64,
) -> Result<i64, StatusCode> {
    Err(StatusCode::Unsupported)
}

/// Kernel errno is translated to the stable Aegis3D status vocabulary.
pub fn status_from_abi_error(error: AbiError) -> StatusCode {
    match error {
        AbiError::UnsupportedHost => StatusCode::Unsupported,
        AbiError::Kernel(errno) => map_errno(errno),
        AbiError::InvalidInput => StatusCode::InvalidArgument,
    }
}

fn extract_draw(commands: &[Command]) -> Result<(Handle, Handle, Handle, u32), StatusCode> {
    let mut pipeline = None;
    let mut draw = None;
    for command in commands {
        match command.opcode().ok_or(StatusCode::CorruptCommand)? {
            CommandOp::SetPipeline => pipeline = Some(Handle(command.resource)),
            CommandOp::Draw => {
                if draw.is_some() {
                    return Err(StatusCode::Unsupported);
                }
                draw = Some((
                    pipeline.ok_or(StatusCode::InvalidState)?,
                    Handle(command.resource),
                    Handle(command.aux),
                    command.a,
                ));
            }
            CommandOp::Nop | CommandOp::Signal => {}
            _ => return Err(StatusCode::Unsupported),
        }
    }
    draw.ok_or(StatusCode::InvalidArgument)
}

impl GraphicsTransport for SyscallTransport {
    fn query_device(&mut self) -> Result<Aegis3dDeviceInfo, StatusCode> {
        let mut info = Aegis3dDeviceInfo::default();
        call6(
            opcode::QUERY_DEVICE,
            &mut info as *mut Aegis3dDeviceInfo as u64,
            0,
            0,
            0,
            0,
        )?;
        Ok(info)
    }

    fn create_context(&mut self, features: u64, quota_bytes: u64) -> Result<ContextId, StatusCode> {
        let value = call6(opcode::CONTEXT_CREATE, features, quota_bytes, 0, 0, 0)?;
        Ok(Handle(
            u32::try_from(value).map_err(|_| StatusCode::OutOfRange)?,
        ))
    }

    fn destroy_context(&mut self, context: ContextId) -> Result<(), StatusCode> {
        call6(opcode::CONTEXT_DESTROY, context.0 as u64, 0, 0, 0, 0).map(|_| ())
    }

    fn allocate_buffer(
        &mut self,
        context: ContextId,
        desc: BufferDesc,
    ) -> Result<BufferId, StatusCode> {
        let value = call6(
            opcode::BUFFER_ALLOC,
            context.0 as u64,
            desc.size,
            desc.usage as u64,
            desc.memory as u64,
            desc.alignment,
        )?;
        Ok(Handle(
            u32::try_from(value).map_err(|_| StatusCode::OutOfRange)?,
        ))
    }

    fn free_buffer(&mut self, context: ContextId, buffer: BufferId) -> Result<(), StatusCode> {
        call6(
            opcode::BUFFER_FREE,
            context.0 as u64,
            buffer.0 as u64,
            0,
            0,
            0,
        )
        .map(|_| ())
    }

    fn create_surface(
        &mut self,
        context: ContextId,
        buffer: BufferId,
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
    ) -> Result<SurfaceId, StatusCode> {
        let request = Aegis3dSurfaceRequest {
            buffer: buffer.0,
            width,
            height,
            stride,
            format: format as u32,
            alpha: 0,
            color_space: 0,
            usage: 0,
        };
        let value = call6(
            opcode::SURFACE_CREATE,
            context.0 as u64,
            &request as *const Aegis3dSurfaceRequest as u64,
            0,
            0,
            0,
        )?;
        Ok(Handle(
            u32::try_from(value).map_err(|_| StatusCode::OutOfRange)?,
        ))
    }

    fn destroy_surface(
        &mut self,
        _context: ContextId,
        _surface: SurfaceId,
    ) -> Result<(), StatusCode> {
        // ABI v1 has no separate surface destroy: surfaces are owned by the
        // context and revoked at context teardown.
        Err(StatusCode::Unsupported)
    }

    fn create_pipeline(
        &mut self,
        context: ContextId,
        stages: u32,
        features: u64,
        shader_checksum: u64,
    ) -> Result<PipelineId, StatusCode> {
        let value = call6(
            opcode::PIPELINE_CREATE,
            context.0 as u64,
            stages as u64,
            features,
            shader_checksum,
            0,
        )?;
        Ok(Handle(
            u32::try_from(value).map_err(|_| StatusCode::OutOfRange)?,
        ))
    }

    fn destroy_pipeline(
        &mut self,
        _context: ContextId,
        _pipeline: PipelineId,
    ) -> Result<(), StatusCode> {
        Err(StatusCode::Unsupported)
    }

    fn submit(
        &mut self,
        context: ContextId,
        commands: &[Command],
        _timeout_ticks: u64,
    ) -> Result<FenceId, StatusCode> {
        let (pipeline, vertex_buffer, surface, count) = extract_draw(commands)?;
        self.last_context = context.0;
        let value = call6(
            opcode::DRAW,
            context.0 as u64,
            pipeline.0 as u64,
            vertex_buffer.0 as u64,
            surface.0 as u64,
            count as u64,
        )?;
        Ok(Handle(
            u32::try_from(value).map_err(|_| StatusCode::OutOfRange)?,
        ))
    }

    fn wait(&mut self, fence: FenceId, timeout_ticks: u64) -> Result<(), StatusCode> {
        call6(
            opcode::FENCE_WAIT,
            self.last_context as u64,
            fence.0 as u64,
            timeout_ticks,
            0,
            0,
        )
        .map(|_| ())
    }

    fn present(
        &mut self,
        context: ContextId,
        surface: SurfaceId,
        fence: FenceId,
    ) -> Result<(), StatusCode> {
        call6(
            opcode::PRESENT,
            context.0 as u64,
            surface.0 as u64,
            fence.0 as u64,
            0,
            0,
        )
        .map(|_| ())
    }
}

/// Write bytes into a kernel-backed GPU buffer.
pub fn buffer_write(
    context: ContextId,
    buffer: BufferId,
    offset: u64,
    bytes: &[u8],
) -> Result<usize, StatusCode> {
    if bytes.is_empty() {
        return Err(StatusCode::InvalidArgument);
    }
    let written = call6(
        opcode::BUFFER_WRITE,
        context.0 as u64,
        buffer.0 as u64,
        offset,
        bytes.as_ptr() as u64,
        bytes.len() as u64,
    )?;
    Ok(written as usize)
}

/// Read bytes from a kernel-backed GPU buffer.
pub fn buffer_read(
    context: ContextId,
    buffer: BufferId,
    offset: u64,
    bytes: &mut [u8],
) -> Result<usize, StatusCode> {
    if bytes.is_empty() {
        return Err(StatusCode::InvalidArgument);
    }
    let read = call6(
        opcode::BUFFER_READ,
        context.0 as u64,
        buffer.0 as u64,
        offset,
        bytes.as_mut_ptr() as u64,
        bytes.len() as u64,
    )?;
    Ok(read as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegis3d::command::Command;

    #[test]
    fn host_transport_fails_closed() {
        let mut transport = SyscallTransport::default();
        assert_eq!(transport.query_device(), Err(StatusCode::Unsupported));
        assert_eq!(
            transport.create_context(1, 4096),
            Err(StatusCode::Unsupported)
        );
    }

    #[test]
    fn draw_extraction_requires_pipeline_and_single_draw() {
        let commands = [
            Command::set_pipeline(Handle(7)),
            Command::draw(Handle(8), 0, 3, 1, Handle(9)),
        ];
        assert_eq!(
            extract_draw(&commands),
            Ok((Handle(7), Handle(8), Handle(9), 3))
        );
        assert_eq!(
            extract_draw(&[Command::draw(Handle(8), 0, 3, 1, Handle(9))]),
            Err(StatusCode::InvalidState)
        );
        assert_eq!(
            extract_draw(&[
                Command::set_pipeline(Handle(7)),
                Command::draw(Handle(8), 0, 3, 1, Handle(9)),
                Command::draw(Handle(8), 0, 3, 1, Handle(9)),
            ]),
            Err(StatusCode::Unsupported)
        );
    }

    #[test]
    fn errno_translation_is_conservative() {
        assert_eq!(map_errno(-22), StatusCode::InvalidArgument);
        assert_eq!(map_errno(-12), StatusCode::OutOfMemory);
        assert_eq!(map_errno(-19), StatusCode::BackendUnavailable);
        assert_eq!(map_errno(-999), StatusCode::Unsupported);
    }
}
