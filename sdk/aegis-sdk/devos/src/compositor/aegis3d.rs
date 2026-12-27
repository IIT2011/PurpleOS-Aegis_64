//! Compositor-facing Aegis3D adapter.
//!
//! The compositor keeps its own software pixel routines. This adapter consumes
//! the stable Aegis3D contract so capability decisions (blur, blending, SDF)
//! come from the verified graphics backend instead of being assumed.

use crate::drivers::aegis3d as service;
use ::aegis3d::capability::Capabilities;
use ::aegis3d::compositor::{BackendCapabilities, DamageRect};
use ::aegis3d::driver::BackendStatus;

use super::surface::Rect;

fn status() -> BackendStatus {
    service::backend_status().unwrap_or_else(|| BackendStatus::software(Capabilities::software()))
}

pub fn backend_capabilities() -> BackendCapabilities {
    BackendCapabilities::from_status(status())
}

pub fn backend_label() -> &'static str {
    status().kind.name()
}

pub fn acceleration_label() -> &'static str {
    let status = status();
    if status.hardware_accelerated() {
        status.level_name()
    } else {
        "software"
    }
}

/// The active compositor may use its blur path only when the backend that is
/// actually selected exposes blur-chain support.
pub fn blur_available() -> bool {
    backend_capabilities().blur_chain != 0
}

pub fn sdf_available() -> bool {
    backend_capabilities().sdf_rounded_rect != 0
}

pub fn alpha_blend_available() -> bool {
    backend_capabilities().alpha_blend != 0
}

/// Convert a compositor rectangle to the ABI damage type without allowing
/// negative coordinates to wrap.
pub fn damage_rect(rect: Rect) -> DamageRect {
    DamageRect {
        x: rect.x.max(0) as u32,
        y: rect.y.max(0) as u32,
        width: rect.w.min(u32::MAX as usize) as u32,
        height: rect.h.min(u32::MAX as usize) as u32,
    }
}


const AEGIS3D_CONF_PATH: &str = "/System/Core/Aegis3D/architecture.conf";
const DEFAULT_AEGIS3D_CONF: &[u8] = b"# Purple OS Aegis3D 3D Architecture Configuration\n\
version = 0.2\n\
render_graph = dag_culling_barriers_aliasing\n\
pbr_brdf = cook_torrance_ggx_aces\n\
spatial_accel = sah_bvh_frustum6\n\
deferred_tiles = 16x16_forward_plus\n\
max_resolution = 8192x4320\n\
ring3_gate = CAP_GPU_SUBMIT\n\
glassy_bridge = enabled\n";

/// Seeds `/System/Core/Aegis3D/architecture.conf` in the OS root VFS if absent.
pub fn seed_aegis3d_root_config() {
    let _ = crate::fs::vfs::mkdir("/System/Core");
    let _ = crate::fs::vfs::mkdir("/System/Core/Aegis3D");
    let mut probe = [0u8; 16];
    if crate::fs::vfs::read(AEGIS3D_CONF_PATH, &mut probe).is_err() {
        let _ = crate::fs::vfs::write(AEGIS3D_CONF_PATH, DEFAULT_AEGIS3D_CONF);
    }
}

/// Builds the active display's Aegis3D + Glassy 3D composite pass descriptor.
pub fn active_3d_composite_pass() -> ::aegis3d::deferred::Glassy3dCompositePass {
    let w = crate::drivers::video::get_width().max(1) as u32;
    let h = crate::drivers::video::get_height().max(1) as u32;
    ::aegis3d::deferred::Glassy3dCompositePass::for_display(
        w,
        h,
        crate::kernel::preferences::glassy_enabled(),
    )
}

/// Validates a Ring-3 process's `CAP_GPU_SUBMIT` isolation boundary before accepting
/// an encoded Aegis3D command buffer.
pub fn submit_isolated_3d_commands(
    encoder: ::aegis3d::pipeline3d::CommandEncoder3D,
) -> Result<usize, i64> {
    crate::kernel::isolation::enforce_gpu_submit(encoder.owner_pid)?;
    let cmds = encoder
        .finish()
        .map_err(|_| -crate::kernel::posix::EINVAL)?;
    Ok(cmds.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_rect_does_not_wrap() {
        let d = damage_rect(Rect::new(-10, -20, 30, 40));
        assert_eq!(d.x, 0);
        assert_eq!(d.y, 0);
        assert_eq!(d.width, 30);
        assert_eq!(d.height, 40);
    }

    #[test]
    fn software_fallback_still_supports_blur_and_sdf() {
        // Without an initialized service this adapter reports the software
        // contract, which is the existing compositor fallback.
        let caps = backend_capabilities();
        assert_eq!(caps.accelerated, 0);
        assert!(blur_available());
        assert!(sdf_available());
    }
}
