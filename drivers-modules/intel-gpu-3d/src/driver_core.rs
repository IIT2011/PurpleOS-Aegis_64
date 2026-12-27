//! Gen12 (Xe-LP / Alder Lake-P) 3D pipeline foundations:
//! 1. 128-bit EU shader ISA emitter (`EuEmitter`)
//! 2. Surface State, Binding Table, Dynamic State, and Instruction heap (`StateHeap`)
//! 3. Display Pipe A primary plane flip (`DisplayPlane`)
//!
//! All encodings follow the Intel Graphics PRM (Gen12 / Xe-LP). None of these
//! modules fabricate GPU execution: hardware submission still requires a live
//! `IntelCommandRing` and physical `8086:46a6` silicon.

#![allow(dead_code)]

use crate::drivers::dma;

// ---------------------------------------------------------------------------
// 1. Gen12 EU (Execution Unit) 128-bit Shader ISA Emitter
// ---------------------------------------------------------------------------

/// Gen12 EU opcodes (Intel PRM Vol 7, "EU Opcodes").
pub mod eu_op {
    pub const NOP: u8 = 0x7E;
    pub const MOV: u8 = 0x61;
    pub const ADD: u8 = 0x40;
    pub const MUL: u8 = 0x41;
    pub const MAD: u8 = 0x31;
    pub const SEND: u8 = 0x31; // 2-src send uses opcode 0x31 in Gen12 encoding
    pub const SEND_MSG: u8 = 0x32;
}

/// Register file selector (2-bit encoding in Gen12 EU operand descriptor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RegFile {
    Arf = 0,
    Grf = 1,
    Imm = 3,
}

/// Execution width (`ExecSize` field, log2(lanes)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ExecSize {
    Simd1 = 0,
    Simd2 = 1,
    Simd4 = 2,
    Simd8 = 3,
    Simd16 = 4,
}

/// Single 128-bit (16-byte) Gen12 EU instruction.
#[derive(Clone, Copy, Debug, Default)]
#[repr(C, align(16))]
pub struct EuInstruction {
    pub words: [u32; 4],
}

impl EuInstruction {
    /// NOP instruction (128 bits).
    pub const fn nop() -> Self {
        Self {
            words: [u32::from_le_bytes([eu_op::NOP, 0, 0, 0]), 0, 0, 0],
        }
    }

    /// Encode a `MOV` (`dst = imm_f32`) targeting a GRF register.
    pub fn mov_imm_f32(exec: ExecSize, dst_grf: u8, dst_subreg: u8, value: f32) -> Self {
        // Word 0: opcode[6:0], exec_size[18:16]
        let w0 = u32::from(eu_op::MOV) | ((exec as u32) << 16);
        // Word 1: dst file=GRF (1), dst reg[15:8], subreg[7:3], src0 file=IMM (3)
        let w1 = (u32::from(RegFile::Grf as u8) << 0)
            | (u32::from(dst_subreg & 0x1F) << 3)
            | (u32::from(dst_grf) << 8)
            | (u32::from(RegFile::Imm as u8) << 16);
        // Word 3: 32-bit immediate float payload.
        Self {
            words: [w0, w1, 0, value.to_bits()],
        }
    }

    /// Encode a register-to-register `MOV` / `ADD` / `MUL` (2-src ALU).
    pub fn alu_grf(opcode: u8, exec: ExecSize, dst_grf: u8, src0_grf: u8, src1_grf: u8) -> Self {
        let w0 = u32::from(opcode) | ((exec as u32) << 16);
        let w1 = (u32::from(RegFile::Grf as u8) << 0)
            | (u32::from(dst_grf) << 8)
            | (u32::from(RegFile::Grf as u8) << 16)
            | (u32::from(src0_grf) << 24);
        let w2 = (u32::from(RegFile::Grf as u8) << 0) | (u32::from(src1_grf) << 8);
        Self {
            words: [w0, w1, w2, 0],
        }
    }

    /// Encode a Gen12 `SEND` to the Render Target Data Port (SFID = 0x5).
    /// Setting `eot = true` marks End-of-Thread (bit 127 / word3 bit 31).
    pub fn send_render_target_write(
        exec: ExecSize,
        payload_grf: u8,
        binding_table_index: u8,
        msg_len: u8,
        eot: bool,
    ) -> Self {
        const SFID_RENDER_CACHE: u32 = 0x5;
        let w0 = u32::from(eu_op::SEND_MSG) | ((exec as u32) << 16) | (SFID_RENDER_CACHE << 24);
        let w1 = (u32::from(RegFile::Grf as u8) << 16) | (u32::from(payload_grf) << 24);
        let desc = (u32::from(binding_table_index) & 0xFF)
            | (0x0C << 14) // RT write message type (SIMD8/16 color)
            | ((u32::from(msg_len) & 0xF) << 25);
        let w3 = if eot { desc | (1 << 31) } else { desc };
        Self {
            words: [w0, w1, 0, w3],
        }
    }

    /// Mark the End-of-Thread bit (Gen12 word3 bit 31).
    pub fn with_eot(mut self) -> Self {
        self.words[3] |= 1 << 31;
        self
    }
}

/// Bounded emitter for Gen12 EU shader kernels (max 64 instructions = 1 KiB).
pub struct EuEmitter {
    insts: [EuInstruction; 64],
    count: usize,
}

impl EuEmitter {
    pub const fn new() -> Self {
        Self {
            insts: [EuInstruction::nop(); 64],
            count: 0,
        }
    }

    pub fn push(&mut self, inst: EuInstruction) -> Result<(), &'static str> {
        if self.count >= self.insts.len() {
            return Err("EU shader exceeds 64-instruction buffer");
        }
        self.insts[self.count] = inst;
        self.count += 1;
        Ok(())
    }

    pub fn as_bytes(&self) -> &[u8] {
        let len_bytes = self.count * core::mem::size_of::<EuInstruction>();
        unsafe { core::slice::from_raw_parts(self.insts.as_ptr() as *const u8, len_bytes) }
    }

    pub fn instruction_count(&self) -> usize {
        self.count
    }

    /// Build a minimal SIMD8 solid-color fragment/pixel shader kernel.
    pub fn build_solid_color_ps(rgba: [f32; 4]) -> Result<Self, &'static str> {
        let mut em = Self::new();
        em.push(EuInstruction::mov_imm_f32(ExecSize::Simd8, 4, 0, rgba[0]))?;
        em.push(EuInstruction::mov_imm_f32(ExecSize::Simd8, 5, 0, rgba[1]))?;
        em.push(EuInstruction::mov_imm_f32(ExecSize::Simd8, 6, 0, rgba[2]))?;
        em.push(EuInstruction::mov_imm_f32(ExecSize::Simd8, 7, 0, rgba[3]))?;
        em.push(EuInstruction::send_render_target_write(
            ExecSize::Simd8,
            4,
            0,
            4,
            true,
        ))?;
        Ok(em)
    }

    /// Build a minimal SIMD8 passthrough vertex shader kernel.
    pub fn build_passthrough_vs() -> Result<Self, &'static str> {
        let mut em = Self::new();
        // Copy input position (r1) -> URB output header payload (r4), then EOT.
        em.push(EuInstruction::alu_grf(
            eu_op::MOV,
            ExecSize::Simd8,
            4,
            1,
            0,
        ))?;
        em.push(EuInstruction::send_render_target_write(
            ExecSize::Simd8,
            4,
            0,
            1,
            true,
        ))?;
        Ok(em)
    }
}

// ---------------------------------------------------------------------------
// 2. Gen12 Surface State, Binding Table, Dynamic & Instruction Heap Allocator
// ---------------------------------------------------------------------------

/// Gen12 `SURFACE_FORMAT` values used by `RENDER_SURFACE_STATE`.
pub mod surface_format {
    pub const R8G8B8A8_UNORM: u32 = 0x0C7;
    pub const B8G8R8A8_UNORM: u32 = 0x0C0;
    pub const B8G8R8X8_UNORM: u32 = 0x0C1;
}

/// 64-byte Gen12 `RENDER_SURFACE_STATE` descriptor (16 dwords, PRM Vol 2d).
#[derive(Clone, Copy, Debug, Default)]
#[repr(C, align(64))]
pub struct RenderSurfaceState {
    pub dwords: [u32; 16],
}

impl RenderSurfaceState {
    /// Encode a linear 2D color render target surface descriptor.
    pub fn new_2d_linear(
        base_gpu_va: u64,
        width: u32,
        height: u32,
        pitch_bytes: u32,
        format: u32,
    ) -> Self {
        const SURFTYPE_2D: u32 = 1;
        let w = width.saturating_sub(1) & 0x3FFF;
        let h = height.saturating_sub(1) & 0x3FFF;
        let p = pitch_bytes.saturating_sub(1) & 0x3FFFF;
        let mut dwords = [0u32; 16];
        // DWord 0: surface type[31:29], format[26:18], linear tile mode = 0
        dwords[0] = (SURFTYPE_2D << 29) | ((format & 0x1FF) << 18);
        // DWord 2: height[29:16], width[13:0]
        dwords[2] = (h << 16) | w;
        // DWord 3: surface pitch[17:0]
        dwords[3] = p;
        // DWord 7: shader channel select R/G/B/A = identity (4,5,6,7)
        dwords[7] = (4 << 25) | (5 << 22) | (6 << 19) | (7 << 16);
        // DWords 8..=9: 64-bit surface base address
        dwords[8] = base_gpu_va as u32;
        dwords[9] = (base_gpu_va >> 32) as u32;
        Self { dwords }
    }
}

/// Coherent DMA bump allocator backing `STATE_BASE_ADDRESS` heaps on Gen12.
///
/// Layout (single contiguous 64 KiB DMA buffer):
/// - `0x0000..0x4000`: Surface State + Binding Table heap (16 KiB)
/// - `0x4000..0x8000`: Dynamic State heap (viewports, samplers, blend) (16 KiB)
/// - `0x8000..0x10000`: Instruction State heap (EU shader kernels) (32 KiB)
pub struct StateHeap {
    ptr: *mut u8,
    phys: u64,
    total_bytes: usize,
    surface_off: usize,
    dynamic_off: usize,
    instruction_off: usize,
}

unsafe impl Send for StateHeap {}

impl StateHeap {
    pub const TOTAL_BYTES: usize = 64 * 1024;
    pub const SURFACE_BASE: usize = 0x0000;
    pub const SURFACE_LIMIT: usize = 0x4000;
    pub const DYNAMIC_BASE: usize = 0x4000;
    pub const DYNAMIC_LIMIT: usize = 0x8000;
    pub const INSTRUCTION_BASE: usize = 0x8000;
    pub const INSTRUCTION_LIMIT: usize = 0x10000;

    /// Allocate and zero a 64 KiB coherent DMA state heap.
    pub fn allocate() -> Result<Self, &'static str> {
        let (ptr, phys) = unsafe { dma::alloc_coherent(Self::TOTAL_BYTES) }
            .ok_or("failed to allocate Gen12 StateHeap DMA buffer")?;
        unsafe {
            ptr.write_bytes(0, Self::TOTAL_BYTES);
        }
        Ok(Self {
            ptr,
            phys,
            total_bytes: Self::TOTAL_BYTES,
            surface_off: Self::SURFACE_BASE,
            dynamic_off: Self::DYNAMIC_BASE,
            instruction_off: Self::INSTRUCTION_BASE,
        })
    }

    pub fn surface_state_base_phys(&self) -> u64 {
        self.phys + Self::SURFACE_BASE as u64
    }

    pub fn dynamic_state_base_phys(&self) -> u64 {
        self.phys + Self::DYNAMIC_BASE as u64
    }

    pub fn instruction_state_base_phys(&self) -> u64 {
        self.phys + Self::INSTRUCTION_BASE as u64
    }

    fn align_up(value: usize, align: usize) -> usize {
        (value + align - 1) & !(align - 1)
    }

    /// Write a 64-byte aligned `RENDER_SURFACE_STATE` and return its offset
    /// relative to `surface_state_base_phys()`.
    pub fn alloc_surface_state(&mut self, state: &RenderSurfaceState) -> Result<u32, &'static str> {
        let off = Self::align_up(self.surface_off, 64);
        let size = core::mem::size_of::<RenderSurfaceState>();
        if off + size > Self::SURFACE_LIMIT {
            return Err("Surface State heap exhausted");
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                state as *const RenderSurfaceState as *const u8,
                self.ptr.add(off),
                size,
            );
        }
        self.surface_off = off + size;
        Ok((off - Self::SURFACE_BASE) as u32)
    }

    /// Write a 32-byte aligned Binding Table referencing surface-state offsets.
    /// Returns its offset relative to `surface_state_base_phys()`.
    pub fn alloc_binding_table(&mut self, surface_offsets: &[u32]) -> Result<u32, &'static str> {
        let off = Self::align_up(self.surface_off, 32);
        let size = surface_offsets.len() * 4;
        if off + size > Self::SURFACE_LIMIT {
            return Err("Binding Table overflowed Surface State heap");
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                surface_offsets.as_ptr() as *const u8,
                self.ptr.add(off),
                size,
            );
        }
        self.surface_off = off + size;
        Ok((off - Self::SURFACE_BASE) as u32)
    }

    /// Upload a 64-byte aligned EU shader kernel into the Instruction heap.
    /// Returns its offset relative to `instruction_state_base_phys()`.
    pub fn upload_shader(&mut self, emitter: &EuEmitter) -> Result<u32, &'static str> {
        let off = Self::align_up(self.instruction_off, 64);
        let bytes = emitter.as_bytes();
        if off + bytes.len() > Self::INSTRUCTION_LIMIT {
            return Err("Instruction State heap exhausted");
        }
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), self.ptr.add(off), bytes.len());
        }
        self.instruction_off = off + bytes.len();
        Ok((off - Self::INSTRUCTION_BASE) as u32)
    }

    /// Allocate `bytes` aligned to `align` inside the Dynamic State heap.
    pub fn alloc_dynamic(&mut self, bytes: usize, align: usize) -> Result<u32, &'static str> {
        let off = Self::align_up(self.dynamic_off, align.max(64));
        if off + bytes > Self::DYNAMIC_LIMIT {
            return Err("Dynamic State heap exhausted");
        }
        self.dynamic_off = off + bytes;
        Ok((off - Self::DYNAMIC_BASE) as u32)
    }

    /// Reset all bump offsets for reuse on the next frame (after GPU fence completes).
    pub fn reset(&mut self) {
        self.surface_off = Self::SURFACE_BASE;
        self.dynamic_off = Self::DYNAMIC_BASE;
        self.instruction_off = Self::INSTRUCTION_BASE;
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

impl Drop for StateHeap {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                dma::free_coherent(self.ptr, self.total_bytes);
            }
            self.ptr = core::ptr::null_mut();
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Gen12 Display Pipe A Primary Plane Flip (KMS scanout foundation)
// ---------------------------------------------------------------------------

/// Gen12 Pipe A primary plane register offsets (Intel Display PRM Vol 2c).
pub mod plane_a_regs {
    pub const PLANE_CTL_1_A: u64 = 0x70180;
    pub const PLANE_STRIDE_1_A: u64 = 0x70188;
    pub const PLANE_POS_1_A: u64 = 0x7018C;
    pub const PLANE_SIZE_1_A: u64 = 0x70190;
    pub const PLANE_SURF_1_A: u64 = 0x7019C;
    pub const PLANE_SURFLIVE_1_A: u64 = 0x701AC;

    pub const PLANE_CTL_ENABLE: u32 = 1 << 31;
    /// Format `B8G8R8X8` / `XRGB8888` (bits 27:24 = 0b0100 on Gen12).
    pub const PLANE_CTL_FORMAT_XRGB8888: u32 = 0b0100 << 24;
    /// Linear tiling = 0 (bits 12:10).
    pub const PLANE_CTL_TILED_LINEAR: u32 = 0;
}

/// Minimal Gen12 primary display plane controller for page flips on Pipe A.
pub struct DisplayPlane {
    mmio: u64,
}

impl DisplayPlane {
    pub const fn new(mmio: u64) -> Self {
        Self { mmio }
    }

    /// Configure Pipe A primary plane for a linear XRGB8888 scanout buffer and
    /// trigger an async flip by writing `PLANE_SURF_1_A`. Polls `PLANE_SURFLIVE_1_A`
    /// with a bounded MMIO loop to confirm the hardware latched the new surface.
    pub fn flip_linear_xrgb(
        &self,
        ggtt_surf_addr: u32,
        width: u16,
        height: u16,
        stride_bytes: u32,
    ) -> Result<(), &'static str> {
        // Linear stride is encoded in units of 64 bytes on Gen12.
        if ggtt_surf_addr & 0xFFF != 0 {
            return Err("display surface must be 4 KiB aligned");
        }
        if width == 0 || height == 0 || stride_bytes < u32::from(width) * 4 {
            return Err("invalid display plane geometry");
        }
        crate::mm::vmm::map_mmio_range(self.mmio + plane_a_regs::PLANE_CTL_1_A, 0x100)?;
        let stride_units = (stride_bytes + 63) / 64;
        let size_val = (u32::from(height - 1) << 16) | u32::from(width - 1);
        let ctl_val = plane_a_regs::PLANE_CTL_ENABLE
            | plane_a_regs::PLANE_CTL_FORMAT_XRGB8888
            | plane_a_regs::PLANE_CTL_TILED_LINEAR;

        unsafe {
            let ctl = (self.mmio + plane_a_regs::PLANE_CTL_1_A) as *mut u32;
            let stride = (self.mmio + plane_a_regs::PLANE_STRIDE_1_A) as *mut u32;
            let pos = (self.mmio + plane_a_regs::PLANE_POS_1_A) as *mut u32;
            let size = (self.mmio + plane_a_regs::PLANE_SIZE_1_A) as *mut u32;
            let surf = (self.mmio + plane_a_regs::PLANE_SURF_1_A) as *mut u32;
            let live = (self.mmio + plane_a_regs::PLANE_SURFLIVE_1_A) as *const u32;

            core::ptr::write_volatile(pos, 0);
            core::ptr::write_volatile(size, size_val);
            core::ptr::write_volatile(stride, stride_units);
            core::ptr::write_volatile(ctl, ctl_val);
            // Writing PLANE_SURF arms the double-buffered flip at next vblank.
            core::ptr::write_volatile(surf, ggtt_surf_addr);

            for _ in 0..200_000u32 {
                let current = core::ptr::read_volatile(live);
                if current == u32::MAX {
                    return Err("PLANE_SURFLIVE_1_A unreadable");
                }
                if (current & !0xFFF) == ggtt_surf_addr {
                    return Ok(());
                }
                core::hint::spin_loop();
            }
        }
        Err("display plane flip timed out waiting for vblank latch")
    }
}
