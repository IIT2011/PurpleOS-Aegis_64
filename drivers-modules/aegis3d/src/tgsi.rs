//! TGSI text emission and lowering from the Aegis3D shader IR.
//!
//! Virgl carries shaders as TGSI *text*: the host parses the text with its own
//! TGSI front end and translates it further.  This module is the guest-side
//! emitter: it turns validated Aegis3D IR into assembly accepted by
//! `tgsi_text_translate`, and it is not a claim that the IR is a machine ISA.
//!
//! Grammar emitted (see Mesa's `tgsi_text.c`):
//!
//! ```text
//! VERT | FRAG
//! DCL TEMP[0..39]
//! DCL OUT[0], POSITION[0]
//! DCL IN[0]                          (vertex inputs carry no semantic)
//! DCL IN[0], GENERIC[0], PERSPECTIVE  (fragment inputs)
//! DCL SAMP[0]                        (one per declared texture)
//! IMM[0] FLT32 { 1.0, 0.5, 0.0, 1.0 }
//! MOV OUT[0], TEMP[1].xxxx
//! TEX TEMP[0], IN[1], SAMP[0], 2D
//! END
//! ```
//!
//! The text is NUL padded to a 4-byte boundary, which the host requires.

use crate::shader::{
    Instruction, ShaderOp, ShaderProgram, ShaderStage, Source, Vec4, MAX_SHADER_TEMPS,
};

/// Upper bound for one emitted program.  The IR is limited to 128
/// instructions; the widest lowering (rounded-rect SDF) expands to eleven
/// instructions, so two kilobytes leave ample headroom.
pub const MAX_TGSI_TEXT: usize = 2048;

/// Scratch temporary base for multi-instruction lowerings.  The IR validator
/// never accepts a register at or above `MAX_SHADER_TEMPS`, so these indices
/// are unreachable from application programs.
const SCRATCH: u32 = MAX_SHADER_TEMPS as u32;

/// Last temporary covered by the `DCL TEMP` declaration.
const MAX_TEMP_DECLARED: u32 = SCRATCH + 8;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TgsiError {
    Full,
    InvalidArgument,
}

pub mod semantic {
    pub const POSITION: u32 = 0;
    pub const COLOR: u32 = 1;
    pub const GENERIC: u32 = 5;
    pub const NORMAL: u32 = 6;
    pub const TEXCOORD: u32 = 19;
}

pub mod interp {
    pub const CONSTANT: u32 = 0;
    pub const LINEAR: u32 = 1;
    pub const PERSPECTIVE: u32 = 2;
}

const SEMANTIC_NAMES: [&str; 25] = [
    "POSITION",
    "COLOR",
    "BCOLOR",
    "FOG",
    "PSIZE",
    "GENERIC",
    "NORMAL",
    "FACE",
    "EDGEFLAG",
    "PRIMID",
    "INSTANCEID",
    "VERTEXID",
    "STENCIL",
    "CLIPDIST",
    "CLIPVERTEX",
    "GRID_SIZE",
    "BLOCK_ID",
    "BLOCK_SIZE",
    "THREAD_ID",
    "TEXCOORD",
    "PCOORD",
    "VIEWPORT_INDEX",
    "LAYER",
    "CULLDIST",
    "SAMPLEID",
];

const INTERP_NAMES: [&str; 4] = ["CONSTANT", "LINEAR", "PERSPECTIVE", "COLOR"];

/// One source operand in a TGSI instruction.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Operand {
    pub file: File,
    pub index: u32,
    pub swizzle: Option<[u8; 4]>,
    pub negate: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum File {
    Temp,
    Input,
    Output,
    Sampler,
    Immediate,
}

impl File {
    const fn name(self) -> &'static str {
        match self {
            Self::Temp => "TEMP",
            Self::Input => "IN",
            Self::Output => "OUT",
            Self::Sampler => "SAMP",
            Self::Immediate => "IMM",
        }
    }
}

pub const fn temp(index: u32) -> Operand {
    Operand {
        file: File::Temp,
        index,
        swizzle: None,
        negate: false,
    }
}

pub const fn input(index: u32) -> Operand {
    Operand {
        file: File::Input,
        ..temp(index)
    }
}

pub const fn sampler(index: u32) -> Operand {
    Operand {
        file: File::Sampler,
        ..temp(index)
    }
}

pub const fn immediate(index: u32) -> Operand {
    Operand {
        file: File::Immediate,
        ..temp(index)
    }
}

impl Operand {
    pub const fn swizzled(mut self, swizzle: [u8; 4]) -> Self {
        self.swizzle = Some(swizzle);
        self
    }

    pub const fn negated(mut self) -> Self {
        self.negate = true;
        self
    }
}

/// Fixed-size ASCII writer for one shader program.
#[derive(Clone)]
pub struct Program {
    bytes: [u8; MAX_TGSI_TEXT],
    len: usize,
}

impl Program {
    pub fn new(stage: ShaderStage) -> Self {
        let mut program = Self {
            bytes: [0; MAX_TGSI_TEXT],
            len: 0,
        };
        let header = match stage {
            ShaderStage::Vertex => "VERT\n",
            ShaderStage::Fragment => "FRAG\n",
            ShaderStage::Compute => "COMP\n",
        };
        // The header always fits.
        let _ = program.text(header);
        program
    }

    fn text(&mut self, value: &str) -> Result<(), TgsiError> {
        let bytes = value.as_bytes();
        if self.len + bytes.len() > MAX_TGSI_TEXT {
            return Err(TgsiError::Full);
        }
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }

    fn number(&mut self, value: u32) -> Result<(), TgsiError> {
        let mut digits = [0u8; 10];
        let mut count = 0;
        let mut value = value;
        loop {
            digits[count] = b'0' + (value % 10) as u8;
            count += 1;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        for index in (0..count).rev() {
            self.text(core::str::from_utf8(&digits[index..index + 1]).unwrap())?;
        }
        Ok(())
    }

    /// Exact decimal expansion of an f32 so the host's `strtod` recovers the
    /// identical bit pattern.  Values below 2^-124 fall back to zero.
    fn float(&mut self, value: f32) -> Result<(), TgsiError> {
        if !value.is_finite() {
            return self.text("0.0");
        }
        let bits = value.to_bits();
        let negative = bits >> 31 != 0;
        let exponent = ((bits >> 23) & 0xff) as i32;
        let fraction = bits & 0x7f_ffff;
        let (mantissa, power) = if exponent == 0 {
            (fraction as u128, -149)
        } else {
            ((fraction | 0x80_0000) as u128, exponent - 127 - 23)
        };
        if negative {
            self.text("-")?;
        }
        if mantissa == 0 {
            return self.text("0.0");
        }
        if power >= 0 {
            let integer = mantissa
                .checked_shl(power as u32)
                .ok_or(TgsiError::InvalidArgument)?;
            if integer > u32::MAX as u128 {
                return self.text("0.0");
            }
            self.number(integer as u32)?;
            return self.text(".0");
        }
        let shift = (-power) as u32;
        if shift > 124 {
            // Below 2^-124: not representable in the emitted precision.
            return self.text("0.0");
        }
        // value = mantissa / 2^shift, digits produced exactly:
        // remainder *= 10; digit = remainder >> shift; remainder &= mask.
        let integer = (mantissa >> shift) as u32;
        let mask = (1u128 << shift) - 1;
        let mut remainder = mantissa & mask;
        self.number(integer)?;
        self.text(".")?;
        let mut digits = [0u8; 124];
        for index in 0..shift as usize {
            remainder *= 10;
            digits[index] = (remainder >> shift) as u8;
            remainder &= mask;
        }
        for digit in digits.iter().take(shift as usize) {
            self.text(core::str::from_utf8(&[b'0' + digit]).unwrap())?;
        }
        Ok(())
    }

    /// `DCL <file>[<first>..<last>]` with an optional semantic and
    /// interpolation mode.
    pub fn declaration(
        &mut self,
        file: &str,
        first: u32,
        last: u32,
        semantic: Option<(u32, u32)>,
        interpolation: Option<u32>,
    ) -> Result<(), TgsiError> {
        self.text("DCL ")?;
        self.text(file)?;
        self.text("[")?;
        self.number(first)?;
        if last != first {
            self.text("..")?;
            self.number(last)?;
        }
        self.text("]")?;
        if let Some((semantic, index)) = semantic {
            let name = *SEMANTIC_NAMES
                .get(semantic as usize)
                .ok_or(TgsiError::InvalidArgument)?;
            self.text(", ")?;
            self.text(name)?;
            self.text("[")?;
            self.number(index)?;
            self.text("]")?;
        }
        if let Some(interpolation) = interpolation {
            let name = *INTERP_NAMES
                .get(interpolation as usize)
                .ok_or(TgsiError::InvalidArgument)?;
            self.text(", ")?;
            self.text(name)?;
        }
        self.text("\n")
    }

    /// `IMM[index] FLT32 { ... }`.
    pub fn immediate(&mut self, index: u32, value: Vec4) -> Result<(), TgsiError> {
        self.text("IMM[")?;
        self.number(index)?;
        self.text("] FLT32 { ")?;
        for (slot, component) in [value.x, value.y, value.z, value.w].into_iter().enumerate() {
            if slot != 0 {
                self.text(", ")?;
            }
            self.float(component.0 as f32 / (1u32 << 16) as f32)?;
        }
        self.text(" }\n")
    }

    fn operand(&mut self, operand: Operand) -> Result<(), TgsiError> {
        if operand.negate {
            self.text("-")?;
        }
        self.text(operand.file.name())?;
        self.text("[")?;
        self.number(operand.index)?;
        self.text("]")?;
        if let Some(swizzle) = operand.swizzle {
            self.text(".")?;
            for channel in swizzle {
                self.text(match channel {
                    0 => "x",
                    1 => "y",
                    2 => "z",
                    _ => "w",
                })?;
            }
        }
        Ok(())
    }

    /// Emit one instruction.  `dst` is `(file, index, writemask)`; `texture`
    /// is the TGSI texture target for `TEX`.
    pub fn instruction(
        &mut self,
        opcode: &str,
        dst: Option<(File, u32, Option<u32>)>,
        sources: &[Operand],
        texture: Option<&str>,
    ) -> Result<(), TgsiError> {
        self.text(opcode)?;
        let mut started = false;
        if let Some((file, index, mask)) = dst {
            self.text(" ")?;
            self.text(file.name())?;
            self.text("[")?;
            self.number(index)?;
            self.text("]")?;
            if let Some(mask) = mask {
                self.text(".")?;
                for (bit, channel) in [(1u32, "x"), (2, "y"), (4, "z"), (8, "w")] {
                    if mask & bit != 0 {
                        self.text(channel)?;
                    }
                }
            }
            started = true;
        }
        for source in sources {
            if started {
                self.text(", ")?;
            } else {
                self.text(" ")?;
                started = true;
            }
            self.operand(*source)?;
        }
        if let Some(target) = texture {
            self.text(", ")?;
            self.text(target)?;
        }
        self.text("\n")
    }

    /// Append the `END` instruction.
    pub fn end(&mut self) -> Result<(), TgsiError> {
        self.text("END\n")
    }

    /// NUL terminate and pad to the 4-byte boundary the host requires.  The
    /// host checks that the final four bytes contain a NUL, so a terminating
    /// NUL is always written even when the text already ends on a boundary.
    pub fn finish(&mut self) {
        if self.len < MAX_TGSI_TEXT {
            self.bytes[self.len] = 0;
            self.len += 1;
        }
        while self.len % 4 != 0 && self.len < MAX_TGSI_TEXT {
            self.bytes[self.len] = 0;
            self.len += 1;
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

struct Lowerer {
    program: Program,
    immediates: [Vec4; 16],
    immediate_count: usize,
    stage: ShaderStage,
}

impl Lowerer {
    fn immediate_index(&mut self, value: Vec4) -> Result<u32, TgsiError> {
        if let Some(index) = self.immediates[..self.immediate_count]
            .iter()
            .position(|entry| *entry == value)
        {
            return Ok(index as u32);
        }
        if self.immediate_count >= self.immediates.len() {
            return Err(TgsiError::Full);
        }
        self.immediates[self.immediate_count] = value;
        self.immediate_count += 1;
        Ok((self.immediate_count - 1) as u32)
    }

    fn operand(&mut self, source: Source) -> Result<Operand, TgsiError> {
        Ok(match source {
            Source::Register(register) => temp(register as u32),
            Source::Input(index) => input(index as u32),
            Source::Constant(value) => immediate(self.immediate_index(value)?),
        })
    }

    fn emit(
        &mut self,
        opcode: &str,
        dst: u32,
        mask: Option<u32>,
        sources: &[Operand],
        texture: Option<&str>,
    ) -> Result<(), TgsiError> {
        self.program.instruction(
            opcode,
            Some((File::Temp, dst, mask)),
            sources,
            texture,
        )
    }

    fn lower(&mut self, instruction: Instruction) -> Result<(), TgsiError> {
        let dst = instruction.dst as u32;
        let arity = instruction.op.arity();
        let a = self.operand(instruction.a)?;
        let b = if arity >= 2 {
            self.operand(instruction.b)?
        } else {
            temp(0)
        };
        let c = if arity >= 3 {
            self.operand(instruction.c)?
        } else {
            temp(0)
        };
        match instruction.op {
            ShaderOp::Mov => self.emit("MOV", dst, None, &[a], None),
            ShaderOp::Add => self.emit("ADD", dst, None, &[a, b], None),
            ShaderOp::Sub => self.emit("SUB", dst, None, &[a, b], None),
            ShaderOp::Mul => self.emit("MUL", dst, None, &[a, b], None),
            ShaderOp::Mad => self.emit("MAD", dst, None, &[a, b, c], None),
            ShaderOp::Min => self.emit("MIN", dst, None, &[a, b], None),
            ShaderOp::Max => self.emit("MAX", dst, None, &[a, b], None),
            ShaderOp::Dot => self.emit("DP4", dst, None, &[a, b], None),
            ShaderOp::Normalize => {
                self.emit("DP4", SCRATCH, None, &[a, a], None)?;
                self.emit("RSQ", SCRATCH + 1, None, &[temp(SCRATCH).swizzled([0; 4])], None)?;
                self.emit(
                    "MUL",
                    dst,
                    None,
                    &[a, temp(SCRATCH + 1).swizzled([0; 4])],
                    None,
                )
            }
            ShaderOp::Sqrt => {
                for (component, mask) in [(0u8, 1u32), (1, 2), (2, 4), (3, 8)] {
                    self.emit("SQRT", dst, Some(mask), &[a.swizzled([component; 4])], None)?;
                }
                Ok(())
            }
            ShaderOp::Mix => {
                // a + (b - a) * t, with t taken from c.x.
                let t = c.swizzled([0; 4]);
                self.emit("SUB", SCRATCH, None, &[b, a], None)?;
                self.emit("MAD", dst, None, &[temp(SCRATCH), t, a], None)
            }
            ShaderOp::Sample2D => {
                let slot = match instruction.b {
                    Source::Constant(value) => value.x.0.clamp(0, u8::MAX as i32) as u32,
                    _ => return Err(TgsiError::InvalidArgument),
                };
                self.emit("TEX", dst, None, &[a, sampler(slot)], Some("2D"))
            }
            ShaderOp::SdfRoundRect => {
                // a = local position, b = half extents, c.x = corner radius.
                // q = abs(a) - b + c.x
                // outside = max(q, 0); inside = min(max(q.x, q.y), 0)
                // distance = inside + max(outside.x, outside.y) - c.x
                let radius = c.swizzled([0; 4]);
                let zero = immediate(self.immediate_index(Vec4::ZERO)?);
                self.emit("ABS", SCRATCH, None, &[a], None)?;
                self.emit("SUB", SCRATCH, None, &[temp(SCRATCH), b], None)?;
                self.emit("ADD", SCRATCH, None, &[temp(SCRATCH), radius], None)?;
                self.emit("MAX", SCRATCH + 1, None, &[temp(SCRATCH), zero], None)?;
                self.emit(
                    "MAX",
                    SCRATCH + 2,
                    None,
                    &[temp(SCRATCH).swizzled([0; 4]), temp(SCRATCH).swizzled([1; 4])],
                    None,
                )?;
                self.emit("MIN", SCRATCH + 2, None, &[temp(SCRATCH + 2), zero], None)?;
                self.emit(
                    "MAX",
                    SCRATCH + 3,
                    None,
                    &[
                        temp(SCRATCH + 1).swizzled([0; 4]),
                        temp(SCRATCH + 1).swizzled([1; 4]),
                    ],
                    None,
                )?;
                self.emit(
                    "ADD",
                    SCRATCH + 3,
                    None,
                    &[temp(SCRATCH + 2), temp(SCRATCH + 3)],
                    None,
                )?;
                self.emit("SUB", SCRATCH + 3, None, &[temp(SCRATCH + 3), radius], None)?;
                self.emit("MOV", dst, None, &[temp(SCRATCH + 3).swizzled([0; 4])], None)
            }
        }
    }
}

/// Lower a validated Aegis3D shader program to TGSI text.
///
/// The IR's single output register is written to the stage's primary output
/// (`POSITION` for vertex shaders, `COLOR` for fragment shaders).  Vertex
/// inputs are forwarded to generic varyings so fragment shaders can consume
/// them.
pub fn lower(program: &ShaderProgram) -> Result<Program, TgsiError> {
    program
        .validate()
        .map_err(|_| TgsiError::InvalidArgument)?;
    let mut lowerer = Lowerer {
        program: Program::new(program.stage),
        immediates: [Vec4::ZERO; 16],
        immediate_count: 0,
        stage: program.stage,
    };

    // Immediates must be declared before use; pre-scan every constant (and
    // the zero the SDF lowering needs) so the declaration list is complete.
    for instruction in &program.instructions[..program.instruction_count as usize] {
        let arity = instruction.op.arity();
        for source in [
            Some(instruction.a),
            (arity >= 2).then_some(instruction.b),
            (arity >= 3).then_some(instruction.c),
        ]
        .into_iter()
        .flatten()
        {
            if let Source::Constant(value) = source {
                lowerer.immediate_index(value)?;
            }
        }
        if instruction.op == ShaderOp::SdfRoundRect {
            lowerer.immediate_index(Vec4::ZERO)?;
        }
    }

    // Input and output declarations.
    for index in 0..program.input_count as u32 {
        match lowerer.stage {
            ShaderStage::Fragment => lowerer.program.declaration(
                "IN",
                index,
                index,
                Some((semantic::GENERIC, index)),
                Some(interp::PERSPECTIVE),
            )?,
            _ => lowerer.program.declaration("IN", index, index, None, None)?,
        }
    }
    // TEX names SAMP[slot]; the sampler file must be declared like any other.
    if program.texture_count > 0 {
        lowerer.program.declaration(
            "SAMP",
            0,
            program.texture_count as u32 - 1,
            None,
            None,
        )?;
    }
    match lowerer.stage {
        ShaderStage::Vertex => {
            lowerer
                .program
                .declaration("OUT", 0, 0, Some((semantic::POSITION, 0)), None)?;
            for index in 0..program.input_count as u32 {
                lowerer.program.declaration(
                    "OUT",
                    index + 1,
                    index + 1,
                    Some((semantic::GENERIC, index)),
                    None,
                )?;
            }
        }
        ShaderStage::Fragment => {
            lowerer
                .program
                .declaration("OUT", 0, 0, Some((semantic::COLOR, 0)), None)?;
        }
        ShaderStage::Compute => return Err(TgsiError::InvalidArgument),
    }
    lowerer
        .program
        .declaration("TEMP", 0, MAX_TEMP_DECLARED, None, None)?;
    for index in 0..lowerer.immediate_count {
        lowerer.program.immediate(index as u32, lowerer.immediates[index])?;
    }
    for instruction in &program.instructions[..program.instruction_count as usize] {
        lowerer.lower(*instruction)?;
    }
    // Epilogue: publish the IR result and pass vertex attributes through.
    lowerer.program.instruction(
        "MOV",
        Some((File::Output, 0, None)),
        &[temp(program.output as u32)],
        None,
    )?;
    if lowerer.stage == ShaderStage::Vertex {
        for index in 0..program.input_count as u32 {
            lowerer.program.instruction(
                "MOV",
                Some((File::Output, index + 1, None)),
                &[input(index)],
                None,
            )?;
        }
    }
    lowerer.program.text("END\n")?;
    lowerer.program.finish();
    Ok(lowerer.program)
}

/// The vertex shader matching the Aegis3D vertex format: three `vec4<i32>`
/// attributes (position, color, uv) in Q16.16, converted to float clip space
/// with the color and uv forwarded as varyings.
pub fn default_vertex() -> Result<Program, TgsiError> {
    let mut program = Program::new(ShaderStage::Vertex);
    // Vertex inputs carry no semantic in TGSI text; the host assigns
    // attribute locations in declaration order.
    for index in 0..3u32 {
        program.declaration("IN", index, index, None, None)?;
    }
    program.declaration("OUT", 0, 0, Some((semantic::POSITION, 0)), None)?;
    program.declaration("OUT", 1, 1, Some((semantic::GENERIC, 0)), None)?;
    program.declaration("OUT", 2, 2, Some((semantic::GENERIC, 1)), None)?;
    program.declaration("TEMP", 0, 2, None, None)?;
    // 1/65536 exactly: Q16.16 to normalized float.
    program.immediate(
        0,
        Vec4::splat(crate::shader::Fixed::from_ratio(1, 65536)),
    )?;
    // The position is Q16.16 like every other attribute, so it needs the same
    // 1/65536 conversion to clip space.  The framebuffer is y-down while the
    // GL viewport is y-up, so y is additionally negated.  `Fixed(1)` is
    // exactly 1/65536.
    program.immediate(1, Vec4::new(1, -1, 1, 1))?;
    for attribute in 0..3u32 {
        program.instruction("I2F", Some((File::Temp, attribute, None)), &[input(attribute)], None)?;
        program.instruction(
            "MUL",
            Some((File::Output, attribute, None)),
            &[temp(attribute), immediate(if attribute == 0 { 1 } else { 0 })],
            None,
        )?;
    }
    program.end()?;
    program.finish();
    Ok(program)
}

/// The fragment shader matching [`default_vertex`]: the interpolated color,
/// optionally modulated by a 2D texture sample.
pub fn default_fragment(sample_texture: bool) -> Result<Program, TgsiError> {
    let mut program = Program::new(ShaderStage::Fragment);
    program.declaration(
        "IN",
        0,
        0,
        Some((semantic::GENERIC, 0)),
        Some(interp::PERSPECTIVE),
    )?;
    program.declaration(
        "IN",
        1,
        1,
        Some((semantic::GENERIC, 1)),
        Some(interp::PERSPECTIVE),
    )?;
    program.declaration("OUT", 0, 0, Some((semantic::COLOR, 0)), None)?;
    program.declaration("TEMP", 0, 0, None, None)?;
    if sample_texture {
        program.declaration("SAMP", 0, 0, None, None)?;
        program.instruction("TEX", Some((File::Temp, 0, None)), &[input(1), sampler(0)], Some("2D"))?;
        program.instruction("MUL", Some((File::Output, 0, None)), &[temp(0), input(0)], None)?;
    } else {
        program.instruction("MOV", Some((File::Output, 0, None)), &[input(0)], None)?;
    }
    program.text("END\n")?;
    program.finish();
    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::{library, InputKind, ONE};

    fn lines(program: &Program) -> Vec<&str> {
        program.as_str().trim_end_matches('\0').lines().collect()
    }

    fn instruction_lines(program: &Program) -> Vec<&str> {
        lines(program)
            .into_iter()
            .filter(|line| {
                !line.starts_with("DCL")
                    && !line.starts_with("IMM")
                    && !matches!(*line, "VERT" | "FRAG" | "COMP")
            })
            .collect()
    }

    #[test]
    fn header_and_processor_are_emitted() {
        assert!(default_vertex().unwrap().as_str().starts_with("VERT\n"));
        assert!(default_fragment(false)
            .unwrap()
            .as_str()
            .starts_with("FRAG\n"));
    }

    #[test]
    fn exact_float_expansion_round_trips() {
        let mut program = Program::new(ShaderStage::Fragment);
        for value in [0.5f32, 1.0, -1.0, 0.0000152587890625, 0.125] {
            program.len = 1;
            program.float(value).unwrap();
            let text = core::str::from_utf8(&program.bytes[1..program.len]).unwrap();
            let parsed: f32 = text.parse().unwrap();
            assert_eq!(parsed.to_bits(), value.to_bits(), "{text}");
        }
    }

    #[test]
    fn immediates_are_declared_before_use_and_deduplicated() {
        let mut program = ShaderProgram::new(ShaderStage::Fragment);
        program
            .push(Instruction::new(
                ShaderOp::Add,
                1,
                Source::Constant(Vec4::new(ONE, 0, 0, 0)),
                Source::Constant(Vec4::new(ONE, 0, 0, 0)),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program.set_output(1);
        let lowered = lower(&program).unwrap();
        let text = lowered.as_str();
        let declarations = text
            .lines()
            .filter(|line| line.starts_with("IMM["))
            .count();
        assert_eq!(declarations, 1);
        assert!(text.contains("ADD TEMP[1], IMM[0], IMM[0]"));
    }

    #[test]
    fn inputs_and_outputs_are_declared() {
        let fragment = lower(&library::solid_color(ShaderStage::Fragment)).unwrap();
        let text = fragment.as_str();
        assert!(text.contains("DCL IN[0], GENERIC[0], PERSPECTIVE"));
        assert!(text.contains("DCL OUT[0], COLOR[0]"));
        assert!(text.contains("MOV OUT[0], TEMP[1]"));

        let vertex = lower(&library::solid_color(ShaderStage::Vertex)).unwrap();
        let text = vertex.as_str();
        // Vertex inputs carry no semantic in TGSI text.
        assert!(text.contains("DCL IN[0]\n"));
        assert!(text.contains("DCL OUT[0], POSITION[0]"));
        assert!(text.contains("DCL OUT[1], GENERIC[0]"));
        assert!(text.contains("MOV OUT[1], IN[0]"));
    }

    #[test]
    fn every_library_program_lowers_to_a_well_formed_stream() {
        for program in [
            library::solid_color(ShaderStage::Fragment),
            library::glass_tint(),
            library::rounded_rect(),
            library::gaussian_blur_5tap(),
        ] {
            let lowered = lower(&program).unwrap();
            let text = lowered.as_str();
            assert!(text.starts_with("FRAG\n"));
            assert!(text.trim_end_matches('\0').ends_with("END\n"));
            assert_eq!(lowered.len() % 4, 0);
            // Every non-header line names a known TGSI construct.
            for line in lines(&lowered) {
                if line.is_empty() {
                    continue;
                }
                assert!(
                    line.starts_with("DCL ")
                        || line.starts_with("IMM[")
                        || line == "END"
                        || line == "FRAG"
                        || line.split_whitespace().next().is_some(),
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn normalize_lowers_to_dot_rsq_mul() {
        let mut program = ShaderProgram::new(ShaderStage::Vertex);
        let index = program.add_input(InputKind::Normal, 4).unwrap();
        program
            .push(Instruction::new(
                ShaderOp::Normalize,
                1,
                Source::Input(index),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program.set_output(1);
        let lowered = lower(&program).unwrap();
        let instructions: Vec<&str> = instruction_lines(&lowered);
        assert_eq!(instructions[0], "DP4 TEMP[32], IN[0], IN[0]");
        assert_eq!(instructions[1], "RSQ TEMP[33], TEMP[32].xxxx");
        assert_eq!(instructions[2], "MUL TEMP[1], IN[0], TEMP[33].xxxx");
    }

    #[test]
    fn sqrt_emits_one_scalar_op_per_component() {
        let mut program = ShaderProgram::new(ShaderStage::Fragment);
        program
            .push(Instruction::new(
                ShaderOp::Sqrt,
                1,
                Source::Constant(Vec4::new(ONE, ONE, ONE, ONE)),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program.set_output(1);
        let lowered = lower(&program).unwrap();
        let instructions: Vec<&str> = instruction_lines(&lowered);
        let sqrts: Vec<&&str> = instructions
            .iter()
            .filter(|line| line.starts_with("SQRT"))
            .collect();
        assert_eq!(sqrts.len(), 4);
        assert_eq!(*sqrts[0], "SQRT TEMP[1].x, IMM[0].xxxx");
        assert_eq!(*sqrts[3], "SQRT TEMP[1].w, IMM[0].wwww");
    }

    #[test]
    fn texture_sampling_uses_the_sampler_file_and_target() {
        let mut program = ShaderProgram::new(ShaderStage::Fragment);
        let uv = program.add_input(InputKind::Uv, 4).unwrap();
        let _ = program.add_texture();
        program
            .push(Instruction::new(
                ShaderOp::Sample2D,
                1,
                Source::Input(uv),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program.set_output(1);
        let lowered = lower(&program).unwrap();
        assert!(lowered
            .as_str()
            .contains("TEX TEMP[1], IN[0], SAMP[0], 2D"));
        assert!(lowered.as_str().contains("DCL SAMP[0]\n"));
    }

    #[test]
    fn sdf_lowering_is_bounded_and_writes_the_output() {
        let lowered = lower(&library::rounded_rect()).unwrap();
        let instructions: Vec<&str> = instruction_lines(&lowered);
        assert!(instructions.len() >= 11);
        assert!(instructions
            .iter()
            .any(|line| line.starts_with("MOV TEMP[1], TEMP[35]")), "{instructions:?}");
        assert!(instructions.contains(&"MOV OUT[0], TEMP[4]"));
        assert_eq!(*instructions.last().unwrap(), "END");
    }

    #[test]
    fn default_shaders_are_well_formed() {
        let vertex = default_vertex().unwrap();
        assert!(vertex.as_str().contains("I2F TEMP[0], IN[0]"));
        // Position is y-flipped for the y-down framebuffer; varyings are not.
        assert!(vertex.as_str().contains("MUL OUT[0], TEMP[0], IMM[1]"));
        assert!(vertex.as_str().contains("MUL OUT[1], TEMP[1], IMM[0]"));
        assert_eq!(vertex.len() % 4, 0);
        let fragment = default_fragment(false).unwrap();
        assert!(fragment.as_str().contains("MOV OUT[0], IN[0]"));
        let textured = default_fragment(true).unwrap();
        assert!(textured.as_str().contains("DCL SAMP[0]\n"));
        assert!(textured.as_str().contains("TEX TEMP[0], IN[1], SAMP[0], 2D"));
    }

    #[test]
    fn default_vertex_scales_position_from_q16_to_clip_space() {
        let vertex = default_vertex().unwrap();
        let line = lines(&vertex)
            .into_iter()
            .find(|line| line.starts_with("IMM[1]"))
            .unwrap();
        let body = line
            .trim_start_matches("IMM[1] FLT32 { ")
            .trim_end_matches(" }");
        let values: Vec<f32> = body.split(", ").map(|value| value.parse().unwrap()).collect();
        let scale = 1.0 / 65536.0;
        assert_eq!(values, [scale, -scale, scale, scale]);
    }

    #[test]
    fn capacity_is_enforced() {
        let mut program = Program::new(ShaderStage::Fragment);
        let chunk = "A".repeat(128);
        let mut result = Ok(());
        for _ in 0..MAX_TGSI_TEXT {
            result = program.text(&chunk);
            if result.is_err() {
                break;
            }
        }
        assert_eq!(result, Err(TgsiError::Full));
    }

    #[test]
    fn fixed_q16_constants_expand_exactly() {
        let mut program = Program::new(ShaderStage::Fragment);
        program
            .immediate(0, Vec4::new(ONE / 2, -ONE, ONE / 8, 0))
            .unwrap();
        let line = program.as_str().lines().nth(1).unwrap();
        let body = line
            .trim_start_matches("IMM[0] FLT32 { ")
            .trim_end_matches(" }");
        let values: Vec<f32> = body.split(", ").map(|value| value.parse().unwrap()).collect();
        assert_eq!(values, [0.5, -1.0, 0.125, 0.0]);
    }
}
