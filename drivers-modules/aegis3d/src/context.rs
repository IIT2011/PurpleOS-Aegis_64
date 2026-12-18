//! Per-application graphics contexts and their lightweight resource tables.

use crate::abi::{BufferId, ContextId, Handle, PixelFormat, StatusCode, SurfaceId};
use crate::capability::feature;

pub const MAX_CONTEXTS: usize = 16;
pub const MAX_SURFACES: usize = 64;
pub const MAX_PIPELINES: usize = 64;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ContextState {
    Active = 0,
    Lost = 1,
    Closing = 2,
    Closed = 3,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Context {
    pub id: ContextId,
    pub pid: u32,
    pub uid: u32,
    pub features: u64,
    pub quota_bytes: u64,
    pub buffers: u32,
    pub command_buffers: u32,
    pub submissions: u64,
    pub completed: u64,
    pub state: ContextState,
    pub created_tick: u64,
}

impl Context {
    pub const fn new(
        id: ContextId,
        pid: u32,
        uid: u32,
        features: u64,
        quota_bytes: u64,
        tick: u64,
    ) -> Self {
        Self {
            id,
            pid,
            uid,
            features,
            quota_bytes,
            buffers: 0,
            command_buffers: 0,
            submissions: 0,
            completed: 0,
            state: ContextState::Active,
            created_tick: tick,
        }
    }

    pub const fn can_use(&self, feature: u64) -> bool {
        matches!(self.state, ContextState::Active) && self.features & feature == feature
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Surface {
    pub id: SurfaceId,
    pub owner: ContextId,
    pub buffer: BufferId,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
    pub presented: u64,
    pub state: SurfaceState,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum SurfaceState {
    #[default]
    Invalid = 0,
    Ready = 1,
    PresentPending = 2,
    Lost = 3,
}

impl Surface {
    pub fn validate(&self) -> Result<(), StatusCode> {
        if !self.id.is_valid()
            || !self.owner.is_valid()
            || !self.buffer.is_valid()
            || self.width == 0
            || self.height == 0
            || self.format == PixelFormat::Invalid
        {
            return Err(StatusCode::InvalidArgument);
        }
        let min_stride = self
            .width
            .checked_mul(self.format.bytes_per_pixel())
            .ok_or(StatusCode::OutOfRange)?;
        if self.stride < min_stride {
            return Err(StatusCode::OutOfRange);
        }
        if !self.stride.is_multiple_of(self.format.bytes_per_pixel()) {
            return Err(StatusCode::InvalidArgument);
        }
        self.height
            .checked_mul(self.stride)
            .ok_or(StatusCode::OutOfRange)?;
        Ok(())
    }

    pub const fn bytes(&self) -> Option<u64> {
        match (self.height as u64).checked_mul(self.stride as u64) {
            Some(v) => Some(v),
            None => None,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Pipeline {
    pub id: Handle,
    pub owner: ContextId,
    pub stages: u32,
    pub features: u64,
    pub shader_checksum: u64,
    pub state: PipelineState,
}

pub mod stage {
    pub const VERTEX: u32 = 1 << 0;
    pub const FRAGMENT: u32 = 1 << 1;
    pub const COMPUTE: u32 = 1 << 2;
    pub const DRAW: u32 = VERTEX | FRAGMENT;
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum PipelineState {
    #[default]
    Invalid = 0,
    Ready = 1,
    Failed = 2,
}

impl Pipeline {
    pub fn validate(&self) -> Result<(), StatusCode> {
        if !self.id.is_valid() || !self.owner.is_valid() {
            return Err(StatusCode::InvalidArgument);
        }
        if self.state != PipelineState::Ready {
            return Err(StatusCode::InvalidState);
        }
        if self.stages & !(stage::DRAW | stage::COMPUTE) != 0 || self.stages == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        Ok(())
    }

    /// Validate the pipeline against the state and granted features of the
    /// context that owns it.  [`Self::validate`] remains available for
    /// callers that only have the pipeline record.
    pub fn validate_in(&self, context: &Context) -> Result<(), StatusCode> {
        self.validate()?;
        if context.id != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if context.state != ContextState::Active {
            return Err(StatusCode::InvalidState);
        }
        if !context.can_use(self.features) {
            return Err(StatusCode::Unsupported);
        }
        if (self.stages & stage::VERTEX != 0 && !context.can_use(feature::VERTEX_SHADER))
            || (self.stages & stage::FRAGMENT != 0 && !context.can_use(feature::FRAGMENT_SHADER))
            || (self.stages & stage::COMPUTE != 0 && !context.can_use(feature::COMPUTE_SHADER))
        {
            return Err(StatusCode::Unsupported);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_stride_must_cover_the_row() {
        let s = Surface {
            id: Handle(1),
            owner: Handle(2),
            buffer: Handle(3),
            width: 100,
            height: 100,
            stride: 399,
            format: PixelFormat::Rgba8Unorm,
            presented: 0,
            state: SurfaceState::Ready,
        };
        assert_eq!(s.validate(), Err(StatusCode::OutOfRange));
        let s = Surface { stride: 400, ..s };
        assert_eq!(s.validate(), Ok(()));
        assert_eq!(s.bytes(), Some(40_000));
    }

    #[test]
    fn zero_sized_surface_is_invalid() {
        let s = Surface::default();
        assert_eq!(s.validate(), Err(StatusCode::InvalidArgument));
    }

    #[test]
    fn surface_stride_must_be_pixel_aligned() {
        let s = Surface {
            id: Handle(1),
            owner: Handle(2),
            buffer: Handle(3),
            width: 2,
            height: 2,
            stride: 10,
            format: PixelFormat::Rgba8Unorm,
            presented: 0,
            state: SurfaceState::Ready,
        };
        assert_eq!(s.validate(), Err(StatusCode::InvalidArgument));
        assert_eq!(Surface { stride: 8, ..s }.validate(), Ok(()));
    }

    #[test]
    fn pipeline_validation_uses_its_context() {
        let context = Context::new(
            Handle(1),
            7,
            1000,
            crate::capability::feature::VERTEX_SHADER,
            4096,
            0,
        );
        let pipeline = Pipeline {
            id: Handle(2),
            owner: Handle(1),
            stages: stage::DRAW,
            features: 0,
            shader_checksum: 1,
            state: PipelineState::Ready,
        };
        // The context granted vertex but not fragment shaders.
        assert_eq!(pipeline.validate_in(&context), Err(StatusCode::Unsupported));
        let vertex_only = Pipeline {
            stages: stage::VERTEX,
            ..pipeline
        };
        assert_eq!(vertex_only.validate_in(&context), Ok(()));
        let mut closed = context;
        closed.state = ContextState::Closed;
        assert_eq!(
            vertex_only.validate_in(&closed),
            Err(StatusCode::InvalidState)
        );
    }

    #[test]
    fn pipeline_requires_a_ready_stage() {
        let mut p = Pipeline {
            id: Handle(1),
            owner: Handle(2),
            stages: stage::DRAW,
            ..Pipeline::default()
        };
        assert_eq!(p.validate(), Err(StatusCode::InvalidState));
        p.state = PipelineState::Ready;
        assert_eq!(p.validate(), Ok(()));
        p.stages = 0;
        assert_eq!(p.validate(), Err(StatusCode::InvalidArgument));
    }

    #[test]
    fn closed_context_cannot_use_features() {
        let mut c = Context::new(Handle(1), 7, 1000, 3, 1024, 0);
        assert!(c.can_use(1));
        c.state = ContextState::Closed;
        assert!(!c.can_use(1));
    }
}
