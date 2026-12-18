//! Virgl command-stream encoding for the Virtio-GPU 3D path.
//!
//! Virgl is the device-side 3D protocol carried by `VIRTIO_GPU_CMD_SUBMIT_3D`:
//! a dword stream of `VIRGL_CCMD_*` commands that create Gallium-style objects
//! (shaders, surfaces, blend/rasterizer/depth state) and issue draws.  This
//! module is the complete guest-side encoder for the pipeline Aegis3D uses.
//!
//! References: virglrenderer `src/virgl_protocol.h` (command and object
//! layout), `src/vrend/vrend_decode.c` (field packing verified against the
//! decoder), and Mesa `p_shader_tokens.h` for TGSI (see [`crate::tgsi`]).
//!
//! Every command is `header:u32` followed by `len` payload dwords, where
//! `header = VIRGL_CMD0(opcode, object, len)`.

use crate::tgsi;

/// Capacity of one command stream.  The kernel submission buffer is larger;
/// this bound keeps the encoder allocation-free and the payload bounded.
pub const MAX_COMMAND_DWORDS: usize = 8192;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VirglError {
    /// The command stream would exceed its fixed capacity.
    Full,
    InvalidArgument,
}

/// `VIRGL_CCMD_*` opcodes (virgl_protocol.h `enum virgl_context_cmd`).
pub mod cmd {
    pub const NOP: u8 = 0;
    pub const CREATE_OBJECT: u8 = 1;
    pub const BIND_OBJECT: u8 = 2;
    pub const DESTROY_OBJECT: u8 = 3;
    pub const SET_VIEWPORT_STATE: u8 = 4;
    pub const SET_FRAMEBUFFER_STATE: u8 = 5;
    pub const SET_VERTEX_BUFFERS: u8 = 6;
    pub const CLEAR: u8 = 7;
    pub const DRAW_VBO: u8 = 8;
    pub const RESOURCE_INLINE_WRITE: u8 = 9;
    pub const SET_SAMPLER_VIEWS: u8 = 10;
    pub const SET_INDEX_BUFFER: u8 = 11;
    pub const SET_CONSTANT_BUFFER: u8 = 12;
    pub const SET_STENCIL_REF: u8 = 13;
    pub const SET_BLEND_COLOR: u8 = 14;
    pub const SET_SCISSOR_STATE: u8 = 15;
    pub const BLIT: u8 = 16;
    pub const RESOURCE_COPY_REGION: u8 = 17;
    pub const BIND_SAMPLER_STATES: u8 = 18;
    pub const BEGIN_QUERY: u8 = 19;
    pub const END_QUERY: u8 = 20;
    pub const GET_QUERY_RESULT: u8 = 21;
    pub const SET_POLYGON_STIPPLE: u8 = 22;
    pub const SET_CLIP_STATE: u8 = 23;
    pub const SET_SAMPLE_MASK: u8 = 24;
    pub const SET_STREAMOUT_TARGETS: u8 = 25;
    pub const SET_RENDER_CONDITION: u8 = 26;
    pub const SET_UNIFORM_BUFFER: u8 = 27;
    pub const SET_SUB_CTX: u8 = 28;
    pub const CREATE_SUB_CTX: u8 = 29;
    pub const DESTROY_SUB_CTX: u8 = 30;
    pub const BIND_SHADER: u8 = 31;
    pub const SET_TESS_STATE: u8 = 32;
    pub const SET_MIN_SAMPLES: u8 = 33;
    pub const SET_SHADER_BUFFERS: u8 = 34;
    pub const SET_SHADER_IMAGES: u8 = 35;
    pub const MEMORY_BARRIER: u8 = 36;
    pub const LAUNCH_GRID: u8 = 37;
    pub const SET_FRAMEBUFFER_STATE_NO_ATTACH: u8 = 38;
    pub const TEXTURE_BARRIER: u8 = 39;
    pub const SET_ATOMIC_BUFFERS: u8 = 40;
    pub const SET_DEBUG_FLAGS: u8 = 41;
    pub const GET_QUERY_RESULT_QBO: u8 = 42;
    pub const TRANSFER3D: u8 = 43;
    pub const END_TRANSFERS: u8 = 44;
    pub const COPY_TRANSFER3D: u8 = 45;
    pub const SET_TWEAKS: u8 = 46;
    pub const CLEAR_TEXTURE: u8 = 47;
    pub const PIPE_RESOURCE_CREATE: u8 = 48;
    pub const PIPE_RESOURCE_SET_TYPE: u8 = 49;
    pub const GET_MEMORY_INFO: u8 = 50;
    pub const SEND_STRING_MARKER: u8 = 51;
    pub const LINK_SHADER: u8 = 52;
    // Video codec commands (53..61), then:
    pub const CLEAR_SURFACE: u8 = 62;
    pub const GET_PIPE_RESOURCE_LAYOUT: u8 = 63;
}

/// `VIRGL_OBJECT_*` types (virgl_protocol.h `enum virgl_object_type`).
pub mod object {
    pub const NULL: u8 = 0;
    pub const BLEND: u8 = 1;
    pub const RASTERIZER: u8 = 2;
    pub const DSA: u8 = 3;
    pub const SHADER: u8 = 4;
    pub const VERTEX_ELEMENTS: u8 = 5;
    pub const SAMPLER_VIEW: u8 = 6;
    pub const SAMPLER_STATE: u8 = 7;
    pub const SURFACE: u8 = 8;
    pub const QUERY: u8 = 9;
    pub const STREAMOUT_TARGET: u8 = 10;
    pub const MSAA_SURFACE: u8 = 11;
}

/// Gallium-facing constants carried in the stream.  Values verified against
/// the reference `p_defines.h`, `virgl_hw.h` and `virgl_protocol.h`.
pub mod pipe {
    /// 2D texture target for surfaces and sampler views.
    pub const TEXTURE_2D: u32 = 2;
    pub const BUFFER: u32 = 0;

    pub const SHADER_VERTEX: u32 = 0;
    pub const SHADER_FRAGMENT: u32 = 1;

    pub const PRIM_TRIANGLES: u32 = 4;

    pub mod bind {
        pub const DEPTH_STENCIL: u32 = 1 << 0;
        pub const RENDER_TARGET: u32 = 1 << 1;
        pub const SAMPLER_VIEW: u32 = 1 << 3;
        pub const VERTEX_BUFFER: u32 = 1 << 4;
        pub const DISPLAY_TARGET: u32 = 1 << 8;
        pub const SCANOUT: u32 = 1 << 14;
    }

    /// `enum virgl_formats` (shared with `PIPE_FORMAT_*` numbering).
    pub mod format {
        pub const B8G8R8A8_UNORM: u32 = 1;
        pub const B8G8R8X8_UNORM: u32 = 2;
        pub const Z24_UNORM_S8_UINT: u32 = 19;
        pub const R32_FLOAT: u32 = 28;
        pub const R32G32B32_FLOAT: u32 = 30;
        pub const R32G32B32A32_FLOAT: u32 = 31;
        pub const R8_UNORM: u32 = 64;
        pub const R8G8_UNORM: u32 = 65;
        pub const R8G8B8A8_UNORM: u32 = 67;
        pub const R32G32B32_SINT: u32 = 199;
        pub const R32G32B32A32_SINT: u32 = 200;
    }

    /// `enum pipe_function` (depth/stencil comparison).
    pub mod func {
        pub const NEVER: u32 = 0;
        pub const LESS: u32 = 1;
        pub const EQUAL: u32 = 2;
        pub const LEQUAL: u32 = 3;
        pub const GREATER: u32 = 4;
        pub const NOTEQUAL: u32 = 5;
        pub const GEQUAL: u32 = 6;
        pub const ALWAYS: u32 = 7;
    }

    /// `enum pipe_blendfactor`.
    pub mod blendfactor {
        pub const ZERO: u32 = 0;
        pub const ONE: u32 = 1;
        pub const SRC_COLOR: u32 = 2;
        pub const SRC_ALPHA: u32 = 3;
        pub const DST_ALPHA: u32 = 4;
        pub const DST_COLOR: u32 = 5;
        pub const CONST_ALPHA: u32 = 8;
        pub const INV_SRC_ALPHA: u32 = 19;
    }

    /// `enum pipe_blendop`.
    pub mod blendop {
        pub const ADD: u32 = 0;
        pub const SUB: u32 = 1;
        pub const MIN: u32 = 2;
        pub const MAX: u32 = 3;
    }

    pub mod wrap {
        pub const REPEAT: u32 = 0;
        pub const CLAMP: u32 = 1;
        pub const CLAMP_TO_EDGE: u32 = 2;
        pub const CLAMP_TO_BORDER: u32 = 3;
        pub const MIRROR_REPEAT: u32 = 4;
    }

    pub mod filter {
        pub const NEAREST: u32 = 0;
        pub const LINEAR: u32 = 1;
    }

    pub mod mipfilter {
        pub const NEAREST: u32 = 0;
        pub const LINEAR: u32 = 1;
        pub const NONE: u32 = 2;
    }

    /// `PIPE_CLEAR_*` buffer mask bits used by `VIRGL_CCMD_CLEAR`.
    pub mod clear {
        pub const DEPTH: u32 = 1 << 0;
        pub const STENCIL: u32 = 1 << 1;
        pub const COLOR0: u32 = 1 << 2;
    }
}

/// Fixed-capacity dword stream with checked growth.  Storage is heap-backed
/// so the stream never occupies the kernel stack.
pub struct CommandStream {
    words: alloc::vec::Vec<u32>,
}

impl Default for CommandStream {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandStream {
    pub fn new() -> Self {
        Self {
            words: alloc::vec::Vec::with_capacity(MAX_COMMAND_DWORDS),
        }
    }

    pub fn reset(&mut self) {
        self.words.clear();
    }

    pub fn words(&self) -> &[u32] {
        &self.words
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    fn begin(&mut self, opcode: u8, object: u8, payload: u32) -> Result<(), VirglError> {
        if self.words.len() + 1 + payload as usize > MAX_COMMAND_DWORDS {
            return Err(VirglError::Full);
        }
        self.words
            .push((opcode as u32) | ((object as u32) << 8) | (payload << 16));
        Ok(())
    }

    fn push(&mut self, value: u32) -> Result<(), VirglError> {
        if self.words.len() >= MAX_COMMAND_DWORDS {
            return Err(VirglError::Full);
        }
        self.words.push(value);
        Ok(())
    }

    fn push_slice(&mut self, values: &[u32]) -> Result<(), VirglError> {
        if self.words.len() + values.len() > MAX_COMMAND_DWORDS {
            return Err(VirglError::Full);
        }
        self.words.extend_from_slice(values);
        Ok(())
    }

    /* ---------------------------------------------------------------------
     * Object creation and binding
     * ------------------------------------------------------------------- */

    /// `VIRGL_CCMD_CREATE_OBJECT` for a blend state (11 payload dwords).
    pub fn create_blend(&mut self, handle: u32, state: &BlendState) -> Result<(), VirglError> {
        if handle == 0 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::CREATE_OBJECT, object::BLEND, 11)?;
        self.push(handle)?;
        self.push(state.s0())?;
        self.push(state.logicop_func)?;
        for cbuf in 0..8 {
            self.push(state.rt[cbuf])?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_CREATE_OBJECT` for a depth/stencil/alpha state (5 dwords).
    pub fn create_dsa(&mut self, handle: u32, state: &DsaState) -> Result<(), VirglError> {
        if handle == 0 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::CREATE_OBJECT, object::DSA, 5)?;
        self.push(handle)?;
        self.push(state.s0())?;
        self.push(state.stencil[0])?;
        self.push(state.stencil[1])?;
        self.push(state.alpha_ref.to_bits())?;
        Ok(())
    }

    /// `VIRGL_CCMD_CREATE_OBJECT` for a rasterizer state (9 dwords).
    pub fn create_rasterizer(
        &mut self,
        handle: u32,
        state: &RasterizerState,
    ) -> Result<(), VirglError> {
        if handle == 0 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::CREATE_OBJECT, object::RASTERIZER, 9)?;
        self.push(handle)?;
        self.push(state.s0())?;
        self.push(state.point_size.to_bits())?;
        self.push(state.sprite_coord_enable)?;
        self.push(state.s3())?;
        self.push(state.line_width.to_bits())?;
        self.push(state.offset_units.to_bits())?;
        self.push(state.offset_scale.to_bits())?;
        self.push(state.offset_clamp.to_bits())?;
        Ok(())
    }

    /// `VIRGL_CCMD_CREATE_OBJECT` for a shader.  `stage` is
    /// `PIPE_SHADER_VERTEX` or `PIPE_SHADER_FRAGMENT`; `text` is a complete
    /// NUL-padded TGSI text program (see [`crate::tgsi`]).
    pub fn create_shader(
        &mut self,
        handle: u32,
        stage: u32,
        text: &[u8],
    ) -> Result<(), VirglError> {
        if handle == 0 || text.is_empty() || !text.len().is_multiple_of(4) {
            return Err(VirglError::InvalidArgument);
        }
        let dwords = text.len() / 4;
        let payload = 5 + dwords as u32;
        self.begin(cmd::CREATE_OBJECT, object::SHADER, payload)?;
        self.push(handle)?;
        self.push(stage)?;
        // Total shader length in bytes: the host rounds it up to derive the
        // expected token count and rejects a mismatch.
        self.push(text.len() as u32)?;
        // Upper bound for the host's expanded token array; text bytes always
        // exceed the number of TGSI tokens they expand to.
        self.push(text.len() as u32)?;
        self.push(0)?; // stream-output outputs
        for chunk in text.chunks_exact(4) {
            self.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_CREATE_OBJECT` for vertex elements (1 + 4n dwords).
    pub fn create_vertex_elements(
        &mut self,
        handle: u32,
        elements: &[VertexElement],
    ) -> Result<(), VirglError> {
        if handle == 0 || elements.is_empty() || elements.len() > 32 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::CREATE_OBJECT, object::VERTEX_ELEMENTS, 1 + 4 * elements.len() as u32)?;
        self.push(handle)?;
        for element in elements {
            self.push(element.src_offset)?;
            self.push(element.instance_divisor)?;
            self.push(element.vertex_buffer_index)?;
            self.push(element.src_format)?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_CREATE_OBJECT` for a surface view of a resource.
    pub fn create_surface(
        &mut self,
        handle: u32,
        resource: u32,
        format: u32,
        first_layer: u16,
        last_layer: u16,
    ) -> Result<(), VirglError> {
        if handle == 0 || resource == 0 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::CREATE_OBJECT, object::SURFACE, 5)?;
        self.push(handle)?;
        self.push(resource)?;
        self.push(format)?;
        self.push(0)?;
        self.push((first_layer as u32) | ((last_layer as u32) << 16))?;
        Ok(())
    }

    /// `VIRGL_CCMD_CREATE_OBJECT` for a sampler view.
    pub fn create_sampler_view(
        &mut self,
        handle: u32,
        resource: u32,
        format: u32,
        target: u32,
        first_layer: u16,
        last_layer: u16,
        level: u32,
        swizzle: u32,
    ) -> Result<(), VirglError> {
        if handle == 0 || resource == 0 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::CREATE_OBJECT, object::SAMPLER_VIEW, 6)?;
        self.push(handle)?;
        self.push(resource)?;
        self.push((format & 0x00ff_ffff) | ((target & 0xff) << 24))?;
        self.push((first_layer as u32) | ((last_layer as u32) << 16))?;
        self.push(level)?;
        self.push(swizzle)?;
        Ok(())
    }

    /// `VIRGL_CCMD_CREATE_OBJECT` for a sampler state (9 dwords).
    pub fn create_sampler_state(
        &mut self,
        handle: u32,
        state: &SamplerState,
    ) -> Result<(), VirglError> {
        if handle == 0 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::CREATE_OBJECT, object::SAMPLER_STATE, 9)?;
        self.push(handle)?;
        self.push(state.s0())?;
        self.push(state.lod_bias.to_bits())?;
        self.push(state.min_lod.to_bits())?;
        self.push(state.max_lod.to_bits())?;
        for border in state.border_color {
            self.push(border)?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_BIND_OBJECT`.
    pub fn bind_object(&mut self, object_type: u8, handle: u32) -> Result<(), VirglError> {
        self.begin(cmd::BIND_OBJECT, object_type, 1)?;
        self.push(handle)
    }

    /// `VIRGL_CCMD_DESTROY_OBJECT`.
    pub fn destroy_object(&mut self, object_type: u8, handle: u32) -> Result<(), VirglError> {
        self.begin(cmd::DESTROY_OBJECT, object_type, 1)?;
        self.push(handle)
    }

    /* ---------------------------------------------------------------------
     * Pipeline state
     * ------------------------------------------------------------------- */

    /// `VIRGL_CCMD_SET_FRAMEBUFFER_STATE` with color buffers and optional
    /// depth/stencil surface.
    pub fn set_framebuffer_state(
        &mut self,
        color_buffers: &[u32],
        zsurf: u32,
    ) -> Result<(), VirglError> {
        if color_buffers.len() > 8 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::SET_FRAMEBUFFER_STATE, 0, 2 + color_buffers.len() as u32)?;
        self.push(color_buffers.len() as u32)?;
        self.push(zsurf)?;
        for buffer in color_buffers {
            self.push(*buffer)?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_SET_VIEWPORT_STATE` for one viewport.
    pub fn set_viewport_state(&mut self, index: u32, viewport: &Viewport) -> Result<(), VirglError> {
        self.begin(cmd::SET_VIEWPORT_STATE, 0, 7)?;
        self.push(index)?;
        for scale in viewport.scale {
            self.push(scale.to_bits())?;
        }
        for translate in viewport.translate {
            self.push(translate.to_bits())?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_SET_SCISSOR_STATE` for one scissor rectangle.
    pub fn set_scissor_state(
        &mut self,
        index: u32,
        min_x: u16,
        min_y: u16,
        max_x: u16,
        max_y: u16,
    ) -> Result<(), VirglError> {
        self.begin(cmd::SET_SCISSOR_STATE, 0, 3)?;
        self.push(index)?;
        self.push((min_x as u32) | ((min_y as u32) << 16))?;
        self.push((max_x as u32) | ((max_y as u32) << 16))
    }

    /// `VIRGL_CCMD_CLEAR`: color is float RGBA, depth a double, stencil an int.
    pub fn clear(
        &mut self,
        buffers: u32,
        color: [f32; 4],
        depth: f64,
        stencil: u32,
    ) -> Result<(), VirglError> {
        self.begin(cmd::CLEAR, 0, 8)?;
        self.push(buffers)?;
        for component in color {
            self.push(component.to_bits())?;
        }
        let bits = depth.to_bits();
        self.push(bits as u32)?;
        self.push((bits >> 32) as u32)?;
        self.push(stencil)
    }

    /// `VIRGL_CCMD_SET_VERTEX_BUFFERS` for `(stride, offset, resource)` tuples.
    pub fn set_vertex_buffers(&mut self, buffers: &[VertexBuffer]) -> Result<(), VirglError> {
        if buffers.is_empty() || buffers.len() > 32 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::SET_VERTEX_BUFFERS, 0, 3 * buffers.len() as u32)?;
        for buffer in buffers {
            self.push(buffer.stride)?;
            self.push(buffer.offset)?;
            self.push(buffer.resource)?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_SET_INDEX_BUFFER`, with index size and offset when bound.
    pub fn set_index_buffer(
        &mut self,
        resource: u32,
        index_size: u32,
        offset: u32,
    ) -> Result<(), VirglError> {
        if resource == 0 {
            self.begin(cmd::SET_INDEX_BUFFER, 0, 1)?;
            return self.push(0);
        }
        self.begin(cmd::SET_INDEX_BUFFER, 0, 3)?;
        self.push(resource)?;
        self.push(index_size)?;
        self.push(offset)
    }

    /// `VIRGL_CCMD_SET_CONSTANT_BUFFER` with raw float bits.
    pub fn set_constant_buffer(
        &mut self,
        stage: u32,
        constants: &[f32],
    ) -> Result<(), VirglError> {
        if constants.len() > 1024 {
            return Err(VirglError::InvalidArgument);
        }
        self.begin(cmd::SET_CONSTANT_BUFFER, 0, 2 + constants.len() as u32)?;
        self.push(stage)?;
        self.push(0)?; // buffer index (unused by the host decoder)
        for constant in constants {
            self.push(constant.to_bits())?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_BIND_SHADER`.
    pub fn bind_shader(&mut self, handle: u32, stage: u32) -> Result<(), VirglError> {
        self.begin(cmd::BIND_SHADER, 0, 2)?;
        self.push(handle)?;
        self.push(stage)
    }

    /// `VIRGL_CCMD_LINK_SHADER` (needed by hosts that link program objects).
    pub fn link_shader(
        &mut self,
        vertex: u32,
        fragment: u32,
        geometry: u32,
        tess_ctrl: u32,
        tess_eval: u32,
        compute: u32,
    ) -> Result<(), VirglError> {
        self.begin(cmd::LINK_SHADER, 0, 6)?;
        for handle in [vertex, fragment, geometry, tess_ctrl, tess_eval, compute] {
            self.push(handle)?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_SET_SAMPLER_VIEWS`.
    pub fn set_sampler_views(
        &mut self,
        stage: u32,
        start_slot: u32,
        handles: &[u32],
    ) -> Result<(), VirglError> {
        self.begin(cmd::SET_SAMPLER_VIEWS, 0, 2 + handles.len() as u32)?;
        self.push(stage)?;
        self.push(start_slot)?;
        self.push_slice(handles)
    }

    /// `VIRGL_CCMD_BIND_SAMPLER_STATES`.
    pub fn bind_sampler_states(
        &mut self,
        stage: u32,
        start_slot: u32,
        handles: &[u32],
    ) -> Result<(), VirglError> {
        self.begin(cmd::BIND_SAMPLER_STATES, 0, 2 + handles.len() as u32)?;
        self.push(stage)?;
        self.push(start_slot)?;
        self.push_slice(handles)
    }

    /// `VIRGL_CCMD_DRAW_VBO` with the full 12-dword draw descriptor.
    pub fn draw_vbo(&mut self, draw: &DrawInfo) -> Result<(), VirglError> {
        self.begin(cmd::DRAW_VBO, 0, 12)?;
        self.push(draw.start)?;
        self.push(draw.count)?;
        self.push(draw.mode)?;
        self.push(u32::from(draw.indexed))?;
        self.push(draw.instance_count)?;
        self.push(draw.index_bias)?;
        self.push(draw.start_instance)?;
        self.push(u32::from(draw.primitive_restart))?;
        self.push(draw.restart_index)?;
        self.push(draw.min_index)?;
        self.push(draw.max_index)?;
        self.push(draw.count_from_stream_output)
    }

    /// `VIRGL_CCMD_TRANSFER3D` (`direction` 1 = to host, 2 = from host).
    pub fn transfer3d(&mut self, transfer: &Transfer3d) -> Result<(), VirglError> {
        self.begin(cmd::TRANSFER3D, 0, 13)?;
        self.transfer_common(transfer)?;
        self.push(transfer.offset)?;
        self.push(transfer.direction)
    }

    fn transfer_common(&mut self, transfer: &Transfer3d) -> Result<(), VirglError> {
        self.push(transfer.resource)?;
        self.push(transfer.level)?;
        self.push(transfer.usage)?;
        self.push(transfer.stride)?;
        self.push(transfer.layer_stride)?;
        self.push(transfer.x)?;
        self.push(transfer.y)?;
        self.push(transfer.z)?;
        self.push(transfer.width)?;
        self.push(transfer.height)?;
        self.push(transfer.depth)
    }

    /// `VIRGL_CCMD_RESOURCE_INLINE_WRITE` with the data dwords inline.
    pub fn resource_inline_write(
        &mut self,
        transfer: &Transfer3d,
        data: &[u32],
    ) -> Result<(), VirglError> {
        self.begin(cmd::RESOURCE_INLINE_WRITE, 0, 11 + data.len() as u32)?;
        self.transfer_common(transfer)?;
        self.push_slice(data)
    }

    /// `VIRGL_CCMD_BLIT` between two resource surfaces.
    pub fn blit(&mut self, blit: &BlitInfo) -> Result<(), VirglError> {
        self.begin(cmd::BLIT, 0, 21)?;
        self.push(
            (blit.mask & 0xff)
                | ((blit.filter & 0x3) << 8)
                | (u32::from(blit.scissor_enable) << 10)
                | (u32::from(blit.render_condition_enable) << 11)
                | (u32::from(blit.alpha_blend) << 12),
        )?;
        self.push((blit.scissor[0] as u32) | ((blit.scissor[1] as u32) << 16))?;
        self.push((blit.scissor[2] as u32) | ((blit.scissor[3] as u32) << 16))?;
        for surface in [blit.dst, blit.src] {
            self.push(surface.resource)?;
            self.push(surface.level)?;
            self.push(surface.format)?;
            self.push(surface.x)?;
            self.push(surface.y)?;
            self.push(surface.z)?;
            self.push(surface.width)?;
            self.push(surface.height)?;
            self.push(surface.depth)?;
        }
        Ok(())
    }

    /// `VIRGL_CCMD_RESOURCE_COPY_REGION`.
    pub fn resource_copy_region(&mut self, copy: &ResourceCopy) -> Result<(), VirglError> {
        self.begin(cmd::RESOURCE_COPY_REGION, 0, 13)?;
        self.push(copy.dst_resource)?;
        self.push(copy.dst_level)?;
        self.push(copy.dst_x)?;
        self.push(copy.dst_y)?;
        self.push(copy.dst_z)?;
        self.push(copy.src_resource)?;
        self.push(copy.src_level)?;
        self.push(copy.src_x)?;
        self.push(copy.src_y)?;
        self.push(copy.src_z)?;
        self.push(copy.width)?;
        self.push(copy.height)?;
        self.push(copy.depth)
    }

    /// `VIRGL_CCMD_MEMORY_BARRIER`.
    pub fn memory_barrier(&mut self, flags: u32) -> Result<(), VirglError> {
        self.begin(cmd::MEMORY_BARRIER, 0, 1)?;
        self.push(flags)
    }

    /// `VIRGL_CCMD_END_TRANSFERS`.
    pub fn end_transfers(&mut self) -> Result<(), VirglError> {
        self.begin(cmd::END_TRANSFERS, 0, 0)
    }
}

/// Packed blend state matching `vrend_decode_create_blend`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BlendState {
    pub independent_blend: bool,
    pub logicop: bool,
    pub dither: bool,
    pub alpha_to_coverage: bool,
    pub alpha_to_one: bool,
    pub logicop_func: u32,
    /// Per-render-target word: enable | rgb func | factors | colormask.
    pub rt: [u32; 8],
}

impl BlendState {
    /// Pack one render-target word from named fields.
    pub const fn target(
        enable: bool,
        rgb_func: u32,
        rgb_src: u32,
        rgb_dst: u32,
        alpha_func: u32,
        alpha_src: u32,
        alpha_dst: u32,
        colormask: u32,
    ) -> u32 {
        (enable as u32)
            | ((rgb_func & 0x7) << 1)
            | ((rgb_src & 0x1f) << 4)
            | ((rgb_dst & 0x1f) << 9)
            | ((alpha_func & 0x7) << 14)
            | ((alpha_src & 0x1f) << 17)
            | ((alpha_dst & 0x1f) << 22)
            | ((colormask & 0xf) << 27)
    }

    pub const fn opaque() -> Self {
        Self {
            independent_blend: false,
            logicop: false,
            dither: false,
            alpha_to_coverage: false,
            alpha_to_one: false,
            logicop_func: 0,
            rt: [Self::target(
                false,
                pipe::blendop::ADD,
                pipe::blendfactor::ZERO,
                pipe::blendfactor::ZERO,
                pipe::blendop::ADD,
                pipe::blendfactor::ZERO,
                pipe::blendfactor::ZERO,
                0xf,
            ); 8],
        }
    }

    pub const fn alpha_blend() -> Self {
        Self {
            rt: [Self::target(
                true,
                pipe::blendop::ADD,
                pipe::blendfactor::SRC_ALPHA,
                pipe::blendfactor::INV_SRC_ALPHA,
                pipe::blendop::ADD,
                pipe::blendfactor::ONE,
                pipe::blendfactor::INV_SRC_ALPHA,
                0xf,
            ); 8],
            ..Self::opaque()
        }
    }

    pub const fn s0(&self) -> u32 {
        (self.independent_blend as u32)
            | ((self.logicop as u32) << 1)
            | ((self.dither as u32) << 2)
            | ((self.alpha_to_coverage as u32) << 3)
            | ((self.alpha_to_one as u32) << 4)
    }
}

/// Depth/stencil/alpha state matching `vrend_decode_create_dsa`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DsaState {
    pub depth_enabled: bool,
    pub depth_writemask: bool,
    pub depth_func: u32,
    pub alpha_enabled: bool,
    pub alpha_func: u32,
    pub stencil: [u32; 2],
    pub alpha_ref: f32,
}

impl DsaState {
    pub const fn depth_only(func: u32) -> Self {
        Self {
            depth_enabled: true,
            depth_writemask: true,
            depth_func: func,
            alpha_enabled: false,
            alpha_func: 0,
            stencil: [0; 2],
            alpha_ref: 0.0,
        }
    }

    pub const fn none() -> Self {
        Self {
            depth_enabled: false,
            depth_writemask: false,
            depth_func: 0,
            alpha_enabled: false,
            alpha_func: 0,
            stencil: [0; 2],
            alpha_ref: 0.0,
        }
    }

    pub const fn s0(&self) -> u32 {
        (self.depth_enabled as u32)
            | ((self.depth_writemask as u32) << 1)
            | ((self.depth_func & 0x7) << 2)
            | ((self.alpha_enabled as u32) << 8)
            | ((self.alpha_func & 0x7) << 9)
    }
}

/// Rasterizer state matching `vrend_decode_create_rasterizer`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RasterizerState {
    pub flatshade: bool,
    pub depth_clip: bool,
    pub cull_face: u32,
    pub fill_front: u32,
    pub fill_back: u32,
    pub scissor: bool,
    pub front_ccw: bool,
    pub half_pixel_center: bool,
    pub bottom_edge_rule: bool,
    pub point_size: f32,
    pub sprite_coord_enable: u32,
    pub line_width: f32,
    pub offset_units: f32,
    pub offset_scale: f32,
    pub offset_clamp: f32,
}

impl Default for RasterizerState {
    fn default() -> Self {
        Self {
            flatshade: false,
            depth_clip: true,
            cull_face: 0,
            fill_front: 0, // PIPE_POLYGON_MODE_FILL
            fill_back: 0,
            scissor: false,
            front_ccw: true,
            half_pixel_center: true,
            bottom_edge_rule: true,
            point_size: 1.0,
            sprite_coord_enable: 0,
            line_width: 1.0,
            offset_units: 0.0,
            offset_scale: 0.0,
            offset_clamp: 0.0,
        }
    }
}

impl RasterizerState {
    pub const fn s0(&self) -> u32 {
        (self.flatshade as u32)
            | ((self.depth_clip as u32) << 1)
            | ((self.cull_face & 0x3) << 8)
            | ((self.fill_front & 0x3) << 10)
            | ((self.fill_back & 0x3) << 12)
            | ((self.scissor as u32) << 14)
            | ((self.front_ccw as u32) << 15)
            | ((self.half_pixel_center as u32) << 29)
            | ((self.bottom_edge_rule as u32) << 30)
    }

    pub const fn s3(&self) -> u32 {
        0
    }
}

/// Sampler state matching `vrend_decode_create_sampler_state`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SamplerState {
    pub wrap_s: u32,
    pub wrap_t: u32,
    pub wrap_r: u32,
    pub min_img_filter: u32,
    pub min_mip_filter: u32,
    pub mag_img_filter: u32,
    pub compare_mode: u32,
    pub compare_func: u32,
    pub max_anisotropy: u32,
    pub lod_bias: f32,
    pub min_lod: f32,
    pub max_lod: f32,
    pub border_color: [u32; 4],
}

impl SamplerState {
    pub const fn nearest_clamp() -> Self {
        Self {
            wrap_s: pipe::wrap::CLAMP_TO_EDGE,
            wrap_t: pipe::wrap::CLAMP_TO_EDGE,
            wrap_r: pipe::wrap::CLAMP_TO_EDGE,
            min_img_filter: pipe::filter::NEAREST,
            min_mip_filter: pipe::mipfilter::NONE,
            mag_img_filter: pipe::filter::NEAREST,
            compare_mode: 0,
            compare_func: 0,
            max_anisotropy: 0,
            lod_bias: 0.0,
            min_lod: 0.0,
            max_lod: 0.0,
            border_color: [0; 4],
        }
    }

    pub const fn linear_clamp() -> Self {
        Self {
            min_img_filter: pipe::filter::LINEAR,
            mag_img_filter: pipe::filter::LINEAR,
            ..Self::nearest_clamp()
        }
    }

    pub const fn s0(&self) -> u32 {
        (self.wrap_s & 0x7)
            | ((self.wrap_t & 0x7) << 3)
            | ((self.wrap_r & 0x7) << 6)
            | ((self.min_img_filter & 0x1) << 9)
            | ((self.min_mip_filter & 0x3) << 11)
            | ((self.mag_img_filter & 0x1) << 13)
            | ((self.compare_mode & 0x1) << 15)
            | ((self.compare_func & 0x7) << 16)
            | ((self.max_anisotropy & 0x1f) << 20)
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct VertexElement {
    pub src_offset: u32,
    pub instance_divisor: u32,
    pub vertex_buffer_index: u32,
    /// `virgl_formats` value, e.g. `R32G32B32A32_SINT`.
    pub src_format: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct VertexBuffer {
    pub stride: u32,
    pub offset: u32,
    pub resource: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawInfo {
    pub start: u32,
    pub count: u32,
    pub mode: u32,
    pub indexed: bool,
    pub instance_count: u32,
    pub index_bias: u32,
    pub start_instance: u32,
    pub primitive_restart: bool,
    pub restart_index: u32,
    pub min_index: u32,
    pub max_index: u32,
    pub count_from_stream_output: u32,
}

impl DrawInfo {
    pub const fn triangles(count: u32) -> Self {
        Self {
            start: 0,
            count,
            mode: pipe::PRIM_TRIANGLES,
            indexed: false,
            instance_count: 1,
            index_bias: 0,
            start_instance: 0,
            primitive_restart: false,
            restart_index: 0,
            min_index: 0,
            max_index: count.saturating_sub(1),
            count_from_stream_output: 0,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Viewport {
    pub scale: [f32; 3],
    pub translate: [f32; 3],
}

impl Viewport {
    /// The standard GL pixel-space viewport: clip space `-1..1` maps to
    /// `0..width` / `0..height` with y pointing up.  Aegis3D window space is
    /// y-down, so vertex shaders flip y for the framebuffer orientation; the
    /// viewport height itself must stay positive for GL.
    pub fn pixel(width: u32, height: u32) -> Self {
        Self {
            scale: [width as f32 / 2.0, height as f32 / 2.0, 0.5],
            translate: [width as f32 / 2.0, height as f32 / 2.0, 0.5],
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Transfer3d {
    pub resource: u32,
    pub level: u32,
    /// `PIPE_TRANSFER_*` usage flags for inline writes.
    pub usage: u32,
    pub stride: u32,
    pub layer_stride: u32,
    pub x: u32,
    pub y: u32,
    pub z: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub offset: u32,
    /// 1 = transfer to host, 2 = transfer from host.
    pub direction: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceRef {
    pub resource: u32,
    pub level: u32,
    pub format: u32,
    pub x: u32,
    pub y: u32,
    pub z: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BlitInfo {
    pub mask: u32,
    pub filter: u32,
    pub scissor_enable: bool,
    pub render_condition_enable: bool,
    pub alpha_blend: bool,
    pub scissor: [u16; 4],
    pub dst: SurfaceRef,
    pub src: SurfaceRef,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ResourceCopy {
    pub dst_resource: u32,
    pub dst_level: u32,
    pub dst_x: u32,
    pub dst_y: u32,
    pub dst_z: u32,
    pub src_resource: u32,
    pub src_level: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub src_z: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

/// Handle allocator for per-context objects.  Handles are never reused inside
/// one stream, so a later command cannot accidentally alias an earlier object.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct HandleAllocator {
    next: u32,
}

impl HandleAllocator {
    pub const fn new() -> Self {
        Self { next: 1 }
    }

    /// Allocate the next handle.  Once the 32-bit space is exhausted this
    /// returns 0 (never a live handle) instead of wrapping back to 1 and
    /// aliasing an object created earlier in the stream.
    pub fn allocate(&mut self) -> u32 {
        let handle = self.next;
        self.next = if handle == 0 || handle == u32::MAX {
            0
        } else {
            handle + 1
        };
        handle
    }

    pub const fn next(&self) -> u32 {
        self.next
    }
}

/// Everything needed to render one triangle batch into a resource surface.
pub struct TriangleBatch<'a> {
    pub target_resource: u32,
    pub target_format: u32,
    pub width: u32,
    pub height: u32,
    pub vertex_resource: u32,
    pub vertex_stride: u32,
    pub vertex_offset: u32,
    pub vertex_count: u32,
    /// `virgl_formats` value describing the vertex attribute components.
    pub vertex_format: u32,
    pub vertex_shader: &'a [u8],
    pub fragment_shader: &'a [u8],
    /// Optional clear color executed before the draw.
    pub clear_color: Option<[f32; 4]>,
    /// Optional `(sampler view, sampler state)` pair for textured draws.
    pub sampler: Option<(u32, u32)>,
}

/// Encode a complete triangle batch: state objects, shaders, surface, bind,
/// optional clear, draw and object teardown.
pub fn encode_triangle_batch(
    stream: &mut CommandStream,
    handles: &mut HandleAllocator,
    batch: &TriangleBatch<'_>,
) -> Result<(), VirglError> {
    if batch.width == 0
        || batch.height == 0
        || batch.vertex_count < 3
        || batch.vertex_resource == 0
        || batch.target_resource == 0
    {
        return Err(VirglError::InvalidArgument);
    }
    let blend = handles.allocate();
    let rasterizer = handles.allocate();
    let dsa = handles.allocate();
    let vertex_shader = handles.allocate();
    let fragment_shader = handles.allocate();
    let elements = handles.allocate();
    let surface = handles.allocate();

    stream.create_blend(blend, &BlendState::opaque())?;
    stream.create_rasterizer(rasterizer, &RasterizerState::default())?;
    stream.create_dsa(dsa, &DsaState::none())?;
    stream.create_shader(vertex_shader, pipe::SHADER_VERTEX, batch.vertex_shader)?;
    stream.create_shader(fragment_shader, pipe::SHADER_FRAGMENT, batch.fragment_shader)?;
    stream.create_vertex_elements(
        elements,
        &[
            VertexElement {
                src_offset: 0,
                instance_divisor: 0,
                vertex_buffer_index: 0,
                src_format: batch.vertex_format,
            },
            VertexElement {
                src_offset: 16,
                instance_divisor: 0,
                vertex_buffer_index: 0,
                src_format: batch.vertex_format,
            },
            VertexElement {
                src_offset: 32,
                instance_divisor: 0,
                vertex_buffer_index: 0,
                src_format: batch.vertex_format,
            },
        ],
    )?;
    stream.create_surface(surface, batch.target_resource, batch.target_format, 0, 0)?;
    stream.set_framebuffer_state(&[surface], 0)?;
    stream.set_viewport_state(0, &Viewport::pixel(batch.width, batch.height))?;
    stream.set_scissor_state(0, 0, 0, batch.width.min(u16::MAX as u32) as u16, batch.height.min(u16::MAX as u32) as u16)?;

    stream.bind_object(object::BLEND, blend)?;
    stream.bind_object(object::RASTERIZER, rasterizer)?;
    stream.bind_object(object::DSA, dsa)?;
    stream.bind_object(object::VERTEX_ELEMENTS, elements)?;
    stream.bind_shader(vertex_shader, pipe::SHADER_VERTEX)?;
    stream.bind_shader(fragment_shader, pipe::SHADER_FRAGMENT)?;
    stream.link_shader(vertex_shader, fragment_shader, 0, 0, 0, 0)?;

    if let Some(color) = batch.clear_color {
        stream.clear(pipe::clear::COLOR0 | pipe::clear::DEPTH, color, 1.0, 0)?;
    }

    stream.set_vertex_buffers(&[VertexBuffer {
        stride: batch.vertex_stride,
        offset: batch.vertex_offset,
        resource: batch.vertex_resource,
    }])?;
    if let Some((view, sampler)) = batch.sampler {
        stream.set_sampler_views(pipe::SHADER_FRAGMENT, 0, &[view])?;
        stream.bind_sampler_states(pipe::SHADER_FRAGMENT, 0, &[sampler])?;
    }
    stream.draw_vbo(&DrawInfo::triangles(batch.vertex_count))?;
    stream.memory_barrier(0)?;

    // Unbind and destroy every object created by this batch so the host
    // object table stays bounded across frames.  Only blend/rasterizer/DSA/
    // vertex-elements are bindable; shaders unbind through BIND_SHADER and
    // surfaces are released by DESTROY_OBJECT alone.
    for (kind, handle) in [
        (object::BLEND, blend),
        (object::RASTERIZER, rasterizer),
        (object::DSA, dsa),
        (object::VERTEX_ELEMENTS, elements),
    ] {
        stream.bind_object(kind, 0)?;
        stream.destroy_object(kind, handle)?;
    }
    stream.bind_shader(0, pipe::SHADER_VERTEX)?;
    stream.bind_shader(0, pipe::SHADER_FRAGMENT)?;
    stream.destroy_object(object::SHADER, vertex_shader)?;
    stream.destroy_object(object::SHADER, fragment_shader)?;
    stream.destroy_object(object::SURFACE, surface)?;
    if batch.sampler.is_some() {
        stream.set_sampler_views(pipe::SHADER_FRAGMENT, 0, &[0])?;
        stream.bind_sampler_states(pipe::SHADER_FRAGMENT, 0, &[0])?;
    }
    Ok(())
}

/// Convenience: encode a clear-only batch into a 3D render target.  This is
/// the smallest operation that proves the host executed a submitted stream.
pub fn encode_clear(
    stream: &mut CommandStream,
    handles: &mut HandleAllocator,
    target_resource: u32,
    target_format: u32,
    width: u32,
    height: u32,
    color: [f32; 4],
) -> Result<(), VirglError> {
    if width == 0 || height == 0 || target_resource == 0 {
        return Err(VirglError::InvalidArgument);
    }
    let surface = handles.allocate();
    stream.create_surface(surface, target_resource, target_format, 0, 0)?;
    stream.set_framebuffer_state(&[surface], 0)?;
    stream.set_scissor_state(0, 0, 0, width.min(u16::MAX as u32) as u16, height.min(u16::MAX as u32) as u16)?;
    stream.clear(
        pipe::clear::COLOR0 | pipe::clear::DEPTH,
        color,
        1.0,
        0,
    )?;
    stream.memory_barrier(0)?;
    // Surfaces are not bindable objects; the framebuffer state holds the only
    // reference and destroying the object releases it.
    stream.destroy_object(object::SURFACE, surface)
}

/// Encode a full-target blit: used to copy a rendered surface to the scanout
/// resource when they are distinct.
pub fn encode_blit_full(
    stream: &mut CommandStream,
    src_resource: u32,
    src_format: u32,
    dst_resource: u32,
    dst_format: u32,
    width: u32,
    height: u32,
) -> Result<(), VirglError> {
    stream.blit(&BlitInfo {
        mask: 0xff,
        filter: 0,
        scissor_enable: false,
        render_condition_enable: false,
        alpha_blend: false,
        scissor: [0, 0, width.min(u16::MAX as u32) as u16, height.min(u16::MAX as u32) as u16],
        dst: SurfaceRef {
            resource: dst_resource,
            level: 0,
            format: dst_format,
            x: 0,
            y: 0,
            z: 0,
            width,
            height,
            depth: 1,
        },
        src: SurfaceRef {
            resource: src_resource,
            level: 0,
            format: src_format,
            x: 0,
            y: 0,
            z: 0,
            width,
            height,
            depth: 1,
        },
    })
}

/// TGSI helper re-exports used by callers assembling batches.
pub use tgsi::{default_fragment, default_vertex};

#[cfg(test)]
mod tests {
    use super::*;

    /// Decode a stream the way `vrend_decode_ctx_submit_cmd` walks it:
    /// every command header's low byte is the opcode and bits 16.. are the
    /// payload length in dwords.
    fn walk(stream: &CommandStream) -> Vec<(u8, u8, usize)> {
        let words = stream.words();
        let mut commands = Vec::new();
        let mut index = 0;
        while index < words.len() {
            let header = words[index];
            let opcode = (header & 0xff) as u8;
            let object = ((header >> 8) & 0xff) as u8;
            let length = (header >> 16) as usize;
            assert!(
                index + length < words.len() + 1,
                "command {opcode} at {index} overruns the stream"
            );
            commands.push((opcode, object, length));
            index += length + 1;
        }
        assert_eq!(index, words.len());
        commands
    }

    fn test_stream() -> (CommandStream, HandleAllocator) {
        (CommandStream::new(), HandleAllocator::new())
    }

    #[test]
    fn command_headers_match_virgl_cmd0() {
        let mut stream = CommandStream::new();
        stream.bind_object(object::BLEND, 7).unwrap();
        let words = stream.words();
        assert_eq!(words[0], (cmd::BIND_OBJECT as u32) | ((object::BLEND as u32) << 8) | (1 << 16));
        assert_eq!(words[1], 7);
    }

    #[test]
    fn object_creation_layouts_match_the_decoder() {
        let mut stream = CommandStream::new();
        stream.create_blend(1, &BlendState::opaque()).unwrap();
        walk(&stream);
        assert_eq!(stream.words()[0] >> 16, 11);

        let mut stream = CommandStream::new();
        stream.create_dsa(1, &DsaState::none()).unwrap();
        assert_eq!(stream.words()[0] >> 16, 5);

        let mut stream = CommandStream::new();
        stream.create_rasterizer(1, &RasterizerState::default()).unwrap();
        assert_eq!(stream.words()[0] >> 16, 9);

        let mut stream = CommandStream::new();
        stream
            .create_vertex_elements(1, &[VertexElement::default(); 3])
            .unwrap();
        assert_eq!(stream.words()[0] >> 16, 13);

        let mut stream = CommandStream::new();
        stream.create_surface(1, 2, pipe::format::B8G8R8A8_UNORM, 0, 0).unwrap();
        assert_eq!(stream.words()[0] >> 16, 5);
    }

    #[test]
    fn shader_object_embeds_the_tgsi_text() {
        let program = tgsi::default_fragment(false).unwrap();
        let text = program.bytes();
        let mut stream = CommandStream::new();
        stream
            .create_shader(3, pipe::SHADER_FRAGMENT, text)
            .unwrap();
        let words = stream.words();
        assert_eq!(words[0] >> 16, 5 + (text.len() / 4) as u32);
        assert_eq!(words[1], 3); // handle
        assert_eq!(words[2], pipe::SHADER_FRAGMENT);
        assert_eq!(words[3], text.len() as u32); // total byte length
        assert_eq!(words[4], text.len() as u32); // token-count upper bound
        assert_eq!(words[5], 0); // stream-out outputs
        // Text is embedded as little-endian dwords.
        for (index, chunk) in text.chunks_exact(4).enumerate() {
            assert_eq!(words[6 + index], u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
    }

    #[test]
    fn draw_payload_matches_the_twelve_dword_layout() {
        let mut stream = CommandStream::new();
        stream.draw_vbo(&DrawInfo::triangles(3)).unwrap();
        let words = stream.words();
        assert_eq!(words[0] >> 16, 12);
        assert_eq!(words[1], 0); // start
        assert_eq!(words[2], 3); // count
        assert_eq!(words[3], pipe::PRIM_TRIANGLES);
        assert_eq!(words[4], 0); // indexed
        assert_eq!(words[5], 1); // instance count
        assert_eq!(words[12], 0); // count from stream output
    }

    #[test]
    fn clear_encodes_float_color_and_double_depth() {
        let mut stream = CommandStream::new();
        stream
            .clear(pipe::clear::COLOR0, [1.0, 0.0, 0.5, 1.0], 0.5, 0)
            .unwrap();
        let words = stream.words();
        assert_eq!(words[0] >> 16, 8);
        assert_eq!(words[1], 4);
        assert_eq!(words[2], 1.0f32.to_bits());
        assert_eq!(words[4], 0.5f32.to_bits());
        let depth = f64::from_bits((words[6] as u64) | ((words[7] as u64) << 32));
        assert_eq!(depth, 0.5);
    }

    #[test]
    fn transfer3d_has_eleven_common_fields_plus_offset_and_direction() {
        let mut stream = CommandStream::new();
        stream
            .transfer3d(&Transfer3d {
                resource: 4,
                width: 16,
                height: 16,
                depth: 1,
                direction: 2,
                ..Transfer3d::default()
            })
            .unwrap();
        let words = stream.words();
        assert_eq!(words[0] >> 16, 13);
        assert_eq!(words[1], 4); // resource
        assert_eq!(words[9], 16); // width
        assert_eq!(words[11], 1); // depth
        assert_eq!(words[12], 0); // offset
        assert_eq!(words[13], 2); // from host
    }

    #[test]
    fn framebuffer_state_bounds_color_buffers() {
        let mut stream = CommandStream::new();
        assert_eq!(
            stream.set_framebuffer_state(&[0; 9], 0),
            Err(VirglError::InvalidArgument)
        );
        let mut stream = CommandStream::new();
        stream.set_framebuffer_state(&[5, 6], 7).unwrap();
        let words = stream.words();
        assert_eq!(words[0] >> 16, 4);
        assert_eq!(words[1], 2);
        assert_eq!(words[2], 7);
        assert_eq!(words[3], 5);
        assert_eq!(words[4], 6);
    }

    #[test]
    fn complete_triangle_batch_is_structurally_valid() {
        let (mut stream, mut handles) = test_stream();
        let vs = tgsi::default_vertex().unwrap();
        let fs = tgsi::default_fragment(false).unwrap();
        encode_triangle_batch(
            &mut stream,
            &mut handles,
            &TriangleBatch {
                target_resource: 1,
                target_format: pipe::format::B8G8R8A8_UNORM,
                width: 64,
                height: 64,
                vertex_resource: 2,
                vertex_stride: 48,
                vertex_offset: 0,
                vertex_count: 3,
                vertex_format: pipe::format::R32G32B32A32_SINT,
                vertex_shader: vs.bytes(),
                fragment_shader: fs.bytes(),
                clear_color: Some([0.0, 0.0, 1.0, 1.0]),
                sampler: None,
            },
        )
        .unwrap();
        let commands = walk(&stream);
        let opcodes: Vec<u8> = commands.iter().map(|c| c.0).collect();
        assert!(opcodes.contains(&cmd::DRAW_VBO));
        assert!(opcodes.contains(&cmd::CLEAR));
        assert!(opcodes.contains(&cmd::SET_FRAMEBUFFER_STATE));
        // Every created object is destroyed again.
        let created: Vec<u8> = commands
            .iter()
            .filter(|c| c.0 == cmd::CREATE_OBJECT)
            .map(|c| c.1)
            .collect();
        let destroyed: Vec<u8> = commands
            .iter()
            .filter(|c| c.0 == cmd::DESTROY_OBJECT)
            .map(|c| c.1)
            .collect();
        assert_eq!(created.len(), destroyed.len());
        for kind in created {
            assert!(destroyed.contains(&kind));
        }
    }

    #[test]
    fn handle_allocator_never_repeats() {
        let mut handles = HandleAllocator::new();
        let mut seen = [0u32; 64];
        for slot in &mut seen {
            *slot = handles.allocate();
        }
        for (index, handle) in seen.iter().enumerate() {
            assert_eq!(*handle, index as u32 + 1);
        }
    }

    #[test]
    fn capacity_is_enforced() {
        let mut stream = CommandStream::new();
        let big = [0u32; MAX_COMMAND_DWORDS];
        stream.push_slice(&big).unwrap();
        assert_eq!(stream.push(0), Err(VirglError::Full));

        let mut stream = CommandStream::new();
        // A single command claiming the whole capacity cannot fit with its
        // one-dword header.
        assert_eq!(
            stream.begin(cmd::NOP, 0, MAX_COMMAND_DWORDS as u32),
            Err(VirglError::Full)
        );
        stream
            .begin(cmd::NOP, 0, MAX_COMMAND_DWORDS as u32 - 1)
            .unwrap();
    }

    #[test]
    fn zero_handles_are_rejected() {
        let mut stream = CommandStream::new();
        assert_eq!(
            stream.create_blend(0, &BlendState::opaque()),
            Err(VirglError::InvalidArgument)
        );
        assert_eq!(
            stream.create_shader(0, pipe::SHADER_VERTEX, b"VERT\nEND\n"),
            Err(VirglError::InvalidArgument)
        );
        assert_eq!(
            stream.create_surface(1, 0, 0, 0, 0),
            Err(VirglError::InvalidArgument)
        );
    }
}
