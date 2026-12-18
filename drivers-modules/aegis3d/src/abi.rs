//! Stable, `repr(C)` data shared by the kernel service and Ring-3 SDK.

use crate::capability::Capabilities;

pub const ABI_VERSION: u32 = 1;
pub const AEGIS3D_MAGIC: u32 = 0x4133_4431; // "A3D1"
/// Native GPU syscall used as the Ring-3 transport.
pub const AEGIS3D_SYSCALL: u64 = 0x1008;

/// Operation selectors passed in the first syscall argument.
pub mod opcode {
    pub const QUERY_DEVICE: u32 = 0x20;
    pub const CONTEXT_CREATE: u32 = 0x21;
    pub const CONTEXT_DESTROY: u32 = 0x22;
    pub const BUFFER_ALLOC: u32 = 0x23;
    pub const BUFFER_FREE: u32 = 0x24;
    pub const BUFFER_WRITE: u32 = 0x25;
    pub const BUFFER_READ: u32 = 0x26;
    pub const SURFACE_CREATE: u32 = 0x27;
    pub const PIPELINE_CREATE: u32 = 0x28;
    pub const DRAW: u32 = 0x29;
    pub const FENCE_WAIT: u32 = 0x2a;
    pub const GET_STATS: u32 = 0x2b;
    pub const GET_DIAGNOSTICS: u32 = 0x2c;
    pub const PRESENT: u32 = 0x2d;
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Handle(pub u32);

impl Handle {
    pub const INVALID: Self = Self(0);

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

pub type ContextId = Handle;
pub type BufferId = Handle;
pub type SurfaceId = Handle;
pub type PipelineId = Handle;
pub type FenceId = Handle;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum PixelFormat {
    #[default]
    Invalid = 0,
    Rgba8Unorm = 1,
    Bgra8Unorm = 2,
    R8Unorm = 3,
    Rg8Unorm = 4,
    Depth32Float = 5,
}

impl PixelFormat {
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::Invalid => 0,
            Self::Rgba8Unorm | Self::Bgra8Unorm | Self::Depth32Float => 4,
            Self::R8Unorm => 1,
            Self::Rg8Unorm => 2,
        }
    }

    pub const fn from_u32(value: u32) -> Option<Self> {
        Some(match value {
            0 => Self::Invalid,
            1 => Self::Rgba8Unorm,
            2 => Self::Bgra8Unorm,
            3 => Self::R8Unorm,
            4 => Self::Rg8Unorm,
            5 => Self::Depth32Float,
            _ => return None,
        })
    }

    pub const fn has_alpha(self) -> bool {
        matches!(self, Self::Rgba8Unorm | Self::Bgra8Unorm)
    }

    pub const fn is_depth(self) -> bool {
        matches!(self, Self::Depth32Float)
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum BufferUsage {
    #[default]
    Invalid = 0,
    Vertex = 1 << 0,
    Index = 1 << 1,
    Uniform = 1 << 2,
    Texture = 1 << 3,
    RenderTarget = 1 << 4,
    DepthTarget = 1 << 5,
    TransferSrc = 1 << 6,
    TransferDst = 1 << 7,
    ShaderResource = 1 << 8,
}

impl BufferUsage {
    pub const fn bits(self) -> u32 {
        self as u32
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum PresentMode {
    #[default]
    Immediate = 0,
    DoubleBuffered = 1,
    TripleBuffered = 2,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dDeviceInfo {
    pub magic: u32,
    pub abi_version: u32,
    pub vendor_id: u16,
    pub device_id: u16,
    pub generation: u16,
    pub backend: u16,
    pub features_lo: u32,
    pub features_hi: u32,
    pub local_memory_bytes: u64,
    pub gpu_va_bits: u8,
    pub queue_count: u8,
    pub max_render_target: u16,
    pub max_texture_2d: u32,
}

impl Aegis3dDeviceInfo {
    pub fn from_capabilities(caps: Capabilities, backend: u16) -> Self {
        Self {
            magic: AEGIS3D_MAGIC,
            abi_version: ABI_VERSION,
            vendor_id: caps.identity.vendor_id,
            device_id: caps.identity.device_id,
            generation: caps.identity.generation,
            backend,
            features_lo: caps.features as u32,
            features_hi: (caps.features >> 32) as u32,
            local_memory_bytes: caps.local_memory_bytes,
            gpu_va_bits: caps.gpu_va_bits,
            queue_count: caps.queue_count,
            max_render_target: caps.max_render_target,
            max_texture_2d: caps.max_texture_2d,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dBufferInfo {
    pub id: u32,
    pub owner: u32,
    pub gpu_address: u64,
    pub size: u64,
    pub alignment: u64,
    pub usage: u32,
    pub format: u32,
    pub mapped: u32,
    pub reserved: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dSurfaceInfo {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
    pub buffer: u32,
    pub blend: u32,
    pub reserved: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dSurfaceRequest {
    pub buffer: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
    pub alpha: u32,
    pub color_space: u32,
    pub usage: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dDrawInfo {
    pub pipeline: u32,
    pub vertex_buffer: u32,
    pub vertex_offset: u32,
    pub vertex_count: u32,
    pub index_buffer: u32,
    pub index_count: u32,
    pub instance_count: u32,
    pub target: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dDispatchInfo {
    pub pipeline: u32,
    pub groups_x: u32,
    pub groups_y: u32,
    pub groups_z: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dPresentInfo {
    pub surface: u32,
    pub fence: u32,
    pub x: i32,
    pub y: i32,
    pub mode: u32,
    pub reserved: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dStats {
    pub buffers: u32,
    pub bytes_allocated: u64,
    pub peak_bytes: u64,
    pub gpu_va_used: u64,
    pub submissions: u64,
    pub completed: u64,
    pub timed_out: u64,
    pub rejected: u64,
    pub contexts: u32,
    pub active_backend: u32,
    pub hardware_accelerated: u32,
    pub reserved: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Aegis3dFault {
    pub code: u32,
    pub context: u32,
    pub resource: u32,
    pub address: u64,
    pub sequence: u64,
    pub ticks: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum StatusCode {
    Ok = 0,
    InvalidArgument = -1,
    InvalidHandle = -2,
    PermissionDenied = -3,
    QuotaExceeded = -4,
    OutOfMemory = -5,
    OutOfRange = -6,
    Busy = -7,
    Timeout = -8,
    Unsupported = -9,
    DeviceLost = -10,
    CorruptCommand = -11,
    InvalidState = -12,
    AlreadyMapped = -13,
    NotMapped = -14,
    BackendUnavailable = -15,
}

impl StatusCode {
    pub const fn is_ok(self) -> bool {
        matches!(self, Self::Ok)
    }
}

pub type Status = Result<(), StatusCode>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_zero_is_invalid() {
        assert!(!Handle::INVALID.is_valid());
        assert!(Handle(7).is_valid());
    }

    #[test]
    fn formats_have_consistent_sizes() {
        assert_eq!(PixelFormat::Rgba8Unorm.bytes_per_pixel(), 4);
        assert_eq!(PixelFormat::R8Unorm.bytes_per_pixel(), 1);
        assert!(PixelFormat::Depth32Float.is_depth());
        assert!(!PixelFormat::Bgra8Unorm.is_depth());
    }

    #[test]
    fn invalid_format_round_trips() {
        assert_eq!(PixelFormat::from_u32(0), Some(PixelFormat::Invalid));
        for format in [
            PixelFormat::Rgba8Unorm,
            PixelFormat::Bgra8Unorm,
            PixelFormat::R8Unorm,
            PixelFormat::Rg8Unorm,
            PixelFormat::Depth32Float,
        ] {
            assert_eq!(PixelFormat::from_u32(format as u32), Some(format));
        }
        assert_eq!(PixelFormat::from_u32(6), None);
    }

    #[test]
    fn abi_structs_are_c_stable() {
        assert_eq!(core::mem::size_of::<Aegis3dBufferInfo>(), 48);
        assert_eq!(core::mem::size_of::<Aegis3dSurfaceInfo>(), 32);
        assert_eq!(core::mem::size_of::<Aegis3dSurfaceRequest>(), 32);
        assert_eq!(core::mem::size_of::<Aegis3dDrawInfo>(), 32);
        assert_eq!(core::mem::size_of::<Aegis3dDispatchInfo>(), 16);
        assert_eq!(core::mem::size_of::<Aegis3dPresentInfo>(), 24);
    }
}
