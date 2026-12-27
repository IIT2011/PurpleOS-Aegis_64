//! Aegis3D Explicit Vulkan/DX12-Style Graphics & Compute Pipeline Architecture.
//!
//! Provides explicit pipeline state objects (PSO), descriptor set layouts,
//! swapchain present modes, timeline semaphores, and typed 3D command encoding
//! designed to be submitted safely across the Ring-3/Ring-0 isolation boundary.

extern crate alloc;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PrimitiveTopology {
    TriangleList,
    TriangleStrip,
    LineList,
    PointList,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CullMode {
    None,
    Front,
    Back,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Never,
    Less,
    LessOrEqual,
    Greater,
    Always,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MsaaSamples {
    X1 = 1,
    X2 = 2,
    X4 = 4,
    X8 = 8,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PresentMode {
    Immediate,
    Mailbox,
    FifoVsync,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BlendState {
    pub enabled: bool,
    pub premultiplied: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DepthStencilState {
    pub depth_test: bool,
    pub depth_write: bool,
    pub compare_op: CompareOp,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GraphicsPipelineDesc {
    pub id: u32,
    pub topology: PrimitiveTopology,
    pub cull_mode: CullMode,
    pub msaa: MsaaSamples,
    pub blend: BlendState,
    pub depth_stencil: DepthStencilState,
    pub vertex_shader_id: u32,
    pub fragment_shader_id: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DescriptorType {
    UniformBuffer,
    StorageBuffer,
    SampledImage,
    StorageImage,
    Sampler,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DescriptorBinding {
    pub binding: u32,
    pub ty: DescriptorType,
    pub count: u32,
}

#[derive(Clone, Debug)]
pub struct DescriptorSetLayout {
    pub id: u32,
    pub bindings: Vec<DescriptorBinding>,
}

#[derive(Copy, Clone, Debug)]
pub struct SwapchainDesc {
    pub width: u32,
    pub height: u32,
    pub image_count: u32, // 2 = double-buffered, 3 = triple-buffered
    pub present_mode: PresentMode,
    pub hdr_scrgb: bool,
}

/// Vulkan-style monotonic 64-bit Timeline Semaphore for CPU/GPU synchronization.
pub struct TimelineSemaphore {
    value: AtomicU64,
}

impl TimelineSemaphore {
    pub const fn new(initial: u64) -> Self {
        Self {
            value: AtomicU64::new(initial),
        }
    }

    pub fn signal(&self, next: u64) {
        self.value.fetch_max(next, Ordering::Release);
    }

    pub fn current(&self) -> u64 {
        self.value.load(Ordering::Acquire)
    }

    pub fn is_reached(&self, target: u64) -> bool {
        self.current() >= target
    }
}

#[derive(Copy, Clone, Debug)]
pub enum Command3D {
    BeginRenderPass {
        color_target: u32,
        depth_target: Option<u32>,
        clear_argb: u32,
        clear_depth: f32,
    },
    SetViewport {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    BindGraphicsPipeline(u32),
    BindDescriptorSet {
        set_index: u32,
        descriptor_id: u32,
    },
    DrawIndexed {
        index_count: u32,
        instance_count: u32,
        first_index: u32,
    },
    DispatchCompute {
        group_x: u32,
        group_y: u32,
        group_z: u32,
    },
    EndRenderPass,
}

/// Validates and records typed 3D GPU commands prior to Ring-3 -> Ring-0 submission.
pub struct CommandEncoder3D {
    pub owner_pid: u32,
    in_render_pass: bool,
    commands: Vec<Command3D>,
}

impl CommandEncoder3D {
    pub fn new(owner_pid: u32) -> Self {
        Self {
            owner_pid,
            in_render_pass: false,
            commands: Vec::new(),
        }
    }

    pub fn begin_render_pass(
        &mut self,
        color_target: u32,
        depth_target: Option<u32>,
        clear_argb: u32,
        clear_depth: f32,
    ) -> Result<(), &'static str> {
        if self.in_render_pass {
            return Err("nested render pass not allowed");
        }
        self.in_render_pass = true;
        self.commands.push(Command3D::BeginRenderPass {
            color_target,
            depth_target,
            clear_argb,
            clear_depth,
        });
        Ok(())
    }

    pub fn set_viewport(&mut self, x: i32, y: i32, width: u32, height: u32) {
        self.commands.push(Command3D::SetViewport {
            x,
            y,
            width: width.min(16_384),
            height: height.min(16_384),
        });
    }

    pub fn bind_pipeline(&mut self, pipeline_id: u32) {
        self.commands.push(Command3D::BindGraphicsPipeline(pipeline_id));
    }

    pub fn bind_descriptor_set(&mut self, set_index: u32, descriptor_id: u32) {
        self.commands.push(Command3D::BindDescriptorSet {
            set_index,
            descriptor_id,
        });
    }

    pub fn draw_indexed(
        &mut self,
        index_count: u32,
        instance_count: u32,
        first_index: u32,
    ) -> Result<(), &'static str> {
        if !self.in_render_pass {
            return Err("draw_indexed outside active render pass");
        }
        self.commands.push(Command3D::DrawIndexed {
            index_count,
            instance_count,
            first_index,
        });
        Ok(())
    }

    pub fn dispatch_compute(&mut self, group_x: u32, group_y: u32, group_z: u32) -> Result<(), &'static str> {
        if self.in_render_pass {
            return Err("dispatch_compute inside active render pass");
        }
        self.commands.push(Command3D::DispatchCompute {
            group_x,
            group_y,
            group_z,
        });
        Ok(())
    }

    pub fn end_render_pass(&mut self) -> Result<(), &'static str> {
        if !self.in_render_pass {
            return Err("end_render_pass without active render pass");
        }
        self.in_render_pass = false;
        self.commands.push(Command3D::EndRenderPass);
        Ok(())
    }

    pub fn finish(self) -> Result<Vec<Command3D>, &'static str> {
        if self.in_render_pass {
            return Err("unclosed render pass in command encoder");
        }
        Ok(self.commands)
    }
}
