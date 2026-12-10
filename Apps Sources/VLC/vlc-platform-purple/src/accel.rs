// SPDX-License-Identifier: LGPL-2.1-or-later
//! VLC Platform Hardware Acceleration Provider for PurpleOS.
//!
//! Directly invokes PurpleOS Category 1 GPU Hardware Acceleration syscalls:
//! - SYS_PURPLE_GPU_GET_CAPS: Probes hardware GPU driver (Intel igd, AMD radeongd, NVIDIA nvgd)
//! - SYS_PURPLE_GPU_BLIT: Direct coherent MMIO/DMA block transfers
//! - SYS_PURPLE_GPU_RECT_FILL: Hardware accelerated color fill
//! - SYS_PURPLE_GPU_CLEAR: Hardware accelerated surface clear
//! - SYS_PURPLE_GPU_SUBMIT_3D: Hardware 3D primitive / packet stream execution

use alloc::{string::String, format};
use vlccore::hw_accel::{HardwareAccelerator, HwAccelType, HwCapabilities};
use crate::syscall::*;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct PurpleGpuRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub color: u32,
    pub _reserved: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct PurpleGpuBlit {
    pub src_ptr: u64,
    pub dst_x: u32,
    pub dst_y: u32,
    pub width: u32,
    pub height: u32,
    pub src_pitch: u32,
    pub _reserved: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct PurpleGpuCaps {
    pub vendor_id: u16,
    pub device_id: u16,
    pub flags: u32,
    pub max_texture_dim: u32,
    pub vram_bytes: u64,
    pub name: [u8; 32],
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct RenderSceneParams {
    pub target_ptr: u64,
    pub width: u32,
    pub height: u32,
    pub primitive: u8,
    pub shade_mode: u8,
    pub texture_mode: u8,
    pub flags: u8,
    pub rot_x_deg: i32,
    pub rot_y_deg: i32,
    pub rot_z_deg: i32,
    pub cam_dist_q16: i32,
    pub base_color: u32,
    pub clear_color: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct Purple3dStats {
    pub frames_rendered: u64,
    pub draw_calls: u64,
    pub tris_submitted: u64,
    pub tris_culled: u64,
    pub tris_clipped: u64,
    pub tris_rasterized: u64,
    pub pixels_shaded: u64,
    pub z_passed: u64,
    pub last_frame_ticks: u64,
    pub backend_kind: u32,
    pub _reserved: u32,
}

#[derive(Clone, Debug)]
pub struct PurpleHardwareAccelerator {
    caps: HwCapabilities,
    active: bool,
    aegis3d: bool,
}

impl Default for PurpleHardwareAccelerator {
    fn default() -> Self {
        Self::new()
    }
}

impl PurpleHardwareAccelerator {
    pub fn new() -> Self {
        Self {
            caps: HwCapabilities::default(),
            active: false,
            aegis3d: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active || self.aegis3d
    }

    pub fn is_aegis3d(&self) -> bool {
        self.aegis3d
    }

    pub fn badge_info(&self) -> (bool, &'static str) {
        if !self.is_active() {
            return (false, "OFF");
        }
        match self.caps.accel_type {
            HwAccelType::IntelIgd => (true, "IGD 3D"),
            HwAccelType::AmdRadeon => (true, "RADEON 3D"),
            HwAccelType::NvidiaNvgd => (true, "NVGD 3D"),
            HwAccelType::Purple2DBlit | HwAccelType::None => {
                if self.aegis3d {
                    (true, "AEGIS3D")
                } else {
                    (true, "2D BLIT")
                }
            }
        }
    }

    pub fn render_3d_scene(&self, params: &mut RenderSceneParams) -> bool {
        if !self.aegis3d {
            return false;
        }
        unsafe {
            syscall2(
                SYS_PURPLE_GPU_SUBMIT_3D,
                0x10,
                params as *mut RenderSceneParams as u64,
            ) == 0
        }
    }

    pub fn query_3d_stats(&self) -> Option<Purple3dStats> {
        let mut stats = Purple3dStats::default();
        let ret = unsafe {
            syscall2(
                SYS_PURPLE_GPU_SUBMIT_3D,
                0x11,
                &mut stats as *mut Purple3dStats as u64,
            )
        };
        if ret == 0 { Some(stats) } else { None }
    }

    /// Probe the kernel GPU hardware acceleration subsystem
    pub fn probe() -> Self {
        let mut raw_caps = PurpleGpuCaps::default();
        let ret = unsafe {
            syscall1(
                SYS_PURPLE_GPU_GET_CAPS,
                &mut raw_caps as *mut PurpleGpuCaps as u64,
            )
        };

        let mut caps = HwCapabilities::default();
        let active;
        let aegis3d;

        if ret == 0 {
            caps.vendor_id = raw_caps.vendor_id;
            caps.device_id = raw_caps.device_id;
            caps.has_hardware_blit = (raw_caps.flags & 0x01) != 0;
            caps.has_hardware_3d = (raw_caps.flags & 0x02) != 0;
            aegis3d = (raw_caps.flags & 0x04) != 0;
            caps.max_surface_width = if raw_caps.max_texture_dim > 0 { raw_caps.max_texture_dim } else { 2048 };
            caps.max_surface_height = caps.max_surface_width;

            if caps.has_hardware_3d {
                caps.accel_type = match raw_caps.vendor_id {
                    0x8086 => HwAccelType::IntelIgd,
                    0x1002 => HwAccelType::AmdRadeon,
                    0x10DE => HwAccelType::NvidiaNvgd,
                    _ => HwAccelType::Purple2DBlit,
                };
            } else if aegis3d || caps.has_hardware_blit {
                caps.accel_type = HwAccelType::Purple2DBlit;
            }

            caps.driver_name = match caps.accel_type {
                HwAccelType::IntelIgd => "Intel HD/Iris Graphics (igd 3D)",
                HwAccelType::AmdRadeon => "AMD Radeon Graphics (radeongd 3D)",
                HwAccelType::NvidiaNvgd => "NVIDIA GeForce (nvgd 3D)",
                HwAccelType::Purple2DBlit => {
                    if aegis3d {
                        "PurpleOS Aegis3D Pipeline + LFB"
                    } else {
                        "PurpleOS GPU Blitter (2D Fast LFB)"
                    }
                }
                HwAccelType::None => "Software Framebuffer",
            };

            active = caps.accel_type.is_hardware() || aegis3d;
        } else {
            active = false;
            aegis3d = false;
        }

        Self { caps, active, aegis3d }
    }
}

impl HardwareAccelerator for PurpleHardwareAccelerator {
    fn accel_type(&self) -> HwAccelType {
        self.caps.accel_type
    }

    fn capabilities(&self) -> HwCapabilities {
        self.caps
    }

    fn blit(
        &mut self,
        src: &[u32],
        src_pitch: u32,
        dst_x: u32,
        dst_y: u32,
        width: u32,
        height: u32,
    ) -> Result<usize, String> {
        let blit_req = PurpleGpuBlit {
            src_ptr: src.as_ptr() as u64,
            dst_x,
            dst_y,
            width,
            height,
            src_pitch,
            _reserved: 0,
        };

        let ret = unsafe {
            syscall1(
                SYS_PURPLE_GPU_BLIT,
                &blit_req as *const PurpleGpuBlit as u64,
            )
        };

        if ret < 0 {
            Err(format!("SYS_PURPLE_GPU_BLIT failed: {}", ret))
        } else {
            Ok(ret as usize)
        }
    }

    fn fill_rect(
        &mut self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        color: u32,
    ) -> Result<(), String> {
        let rect_req = PurpleGpuRect {
            x,
            y,
            width,
            height,
            color,
            _reserved: 0,
        };

        let ret = unsafe {
            syscall1(
                SYS_PURPLE_GPU_RECT_FILL,
                &rect_req as *const PurpleGpuRect as u64,
            )
        };

        if ret < 0 {
            Err(format!("SYS_PURPLE_GPU_RECT_FILL failed: {}", ret))
        } else {
            Ok(())
        }
    }

    fn clear(&mut self, color: u32) -> Result<(), String> {
        let ret = unsafe { syscall1(SYS_PURPLE_GPU_CLEAR, color as u64) };
        if ret < 0 {
            Err(format!("SYS_PURPLE_GPU_CLEAR failed: {}", ret))
        } else {
            Ok(())
        }
    }

    fn submit_3d_batch(&mut self, op: u32, arg1: u64, arg2: u64) -> Result<(), String> {
        let ret = unsafe { syscall3(SYS_PURPLE_GPU_SUBMIT_3D, op as u64, arg1, arg2) };
        if ret < 0 {
            Err(format!("SYS_PURPLE_GPU_SUBMIT_3D failed: {}", ret))
        } else {
            Ok(())
        }
    }
}
