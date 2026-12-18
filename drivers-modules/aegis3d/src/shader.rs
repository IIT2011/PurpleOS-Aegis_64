//! Hardware-independent shader IR, validator and reference executor.
//!
//! The IR is a small SIMD (vec4) fixed-point instruction set.  It is the
//! compilation boundary: applications submit standardized programs, never
//! vendor instructions.  The reference executor is a real, tested software
//! backend.  Hardware code generation is reported as unavailable until a
//! verified encoder exists; the IR is not misrepresented as Intel or Adreno
//! machine code.

pub const ONE: i32 = 1 << 16;
pub const HALF: i32 = 1 << 15;
pub const MAX_SHADER_TEMPS: usize = 32;
pub const MAX_SHADER_INPUTS: usize = 16;
pub const MAX_SHADER_TEXTURES: usize = 16;
pub const MAX_SHADER_INSTRUCTIONS: usize = 128;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Fixed(pub i32);

impl Fixed {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(ONE);
    pub const HALF: Self = Self(HALF);

    pub const fn from_int(value: i32) -> Self {
        let shifted = (value as i64) << 16;
        if shifted > i32::MAX as i64 {
            Self(i32::MAX)
        } else if shifted < i32::MIN as i64 {
            Self(i32::MIN)
        } else {
            Self(shifted as i32)
        }
    }

    pub const fn from_ratio(num: i32, den: i32) -> Self {
        if den == 0 {
            Self::ZERO
        } else {
            Self((((num as i64) << 16) / den as i64) as i32)
        }
    }

    #[inline]
    pub const fn add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    #[inline]
    pub const fn sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    #[inline]
    pub const fn mul(self, other: Self) -> Self {
        Self((((self.0 as i64) * (other.0 as i64)) >> 16) as i32)
    }

    #[inline]
    pub const fn div(self, other: Self) -> Self {
        if other.0 == 0 {
            Self::ZERO
        } else {
            let value = ((self.0 as i64) << 16) / other.0 as i64;
            let bounded = if value < i32::MIN as i64 {
                i32::MIN as i64
            } else if value > i32::MAX as i64 {
                i32::MAX as i64
            } else {
                value
            };
            Self(bounded as i32)
        }
    }

    #[inline]
    pub const fn min(self, other: Self) -> Self {
        Self(if self.0 < other.0 { self.0 } else { other.0 })
    }

    #[inline]
    pub const fn max(self, other: Self) -> Self {
        Self(if self.0 > other.0 { self.0 } else { other.0 })
    }

    #[inline]
    pub const fn abs(self) -> Self {
        if self.0 == i32::MIN {
            Self(i32::MAX)
        } else if self.0 < 0 {
            Self(-self.0)
        } else {
            self
        }
    }

    #[inline]
    pub const fn clamp(self, lo: Self, hi: Self) -> Self {
        self.max(lo).min(hi)
    }

    pub fn sqrt(self) -> Self {
        if self.0 <= 0 {
            Self::ZERO
        } else {
            Self(isqrt64((self.0 as u64) << 16).min(i32::MAX as u64) as i32)
        }
    }
}

fn isqrt64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = 1u64 << ((64 - n.leading_zeros()).div_ceil(2));
    loop {
        let next = (x + n / x) >> 1;
        if next >= x {
            return x;
        }
        x = next;
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Vec4 {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
    pub w: Fixed,
}

impl Vec4 {
    pub const ZERO: Self = Self {
        x: Fixed::ZERO,
        y: Fixed::ZERO,
        z: Fixed::ZERO,
        w: Fixed::ZERO,
    };

    pub const fn new(x: i32, y: i32, z: i32, w: i32) -> Self {
        Self {
            x: Fixed(x),
            y: Fixed(y),
            z: Fixed(z),
            w: Fixed(w),
        }
    }

    pub const fn splat(v: Fixed) -> Self {
        Self {
            x: v,
            y: v,
            z: v,
            w: v,
        }
    }

    pub const fn add(self, o: Self) -> Self {
        Self {
            x: self.x.add(o.x),
            y: self.y.add(o.y),
            z: self.z.add(o.z),
            w: self.w.add(o.w),
        }
    }

    pub const fn sub(self, o: Self) -> Self {
        Self {
            x: self.x.sub(o.x),
            y: self.y.sub(o.y),
            z: self.z.sub(o.z),
            w: self.w.sub(o.w),
        }
    }

    pub const fn mul(self, o: Self) -> Self {
        Self {
            x: self.x.mul(o.x),
            y: self.y.mul(o.y),
            z: self.z.mul(o.z),
            w: self.w.mul(o.w),
        }
    }

    pub const fn mad(self, b: Self, c: Self) -> Self {
        self.mul(b).add(c)
    }

    pub const fn min(self, o: Self) -> Self {
        Self {
            x: self.x.min(o.x),
            y: self.y.min(o.y),
            z: self.z.min(o.z),
            w: self.w.min(o.w),
        }
    }

    pub const fn max(self, o: Self) -> Self {
        Self {
            x: self.x.max(o.x),
            y: self.y.max(o.y),
            z: self.z.max(o.z),
            w: self.w.max(o.w),
        }
    }

    pub const fn abs(self) -> Self {
        Self {
            x: self.x.abs(),
            y: self.y.abs(),
            z: self.z.abs(),
            w: self.w.abs(),
        }
    }

    pub const fn broadcast(self, component: Component) -> Self {
        let v = match component {
            Component::X => self.x,
            Component::Y => self.y,
            Component::Z => self.z,
            Component::W => self.w,
        };
        Self::splat(v)
    }

    pub fn dot(self, o: Self) -> Fixed {
        // The four products do not fit an i64 together; accumulate in i128 and
        // saturate instead of wrapping.
        let sum = (self.x.0 as i128) * (o.x.0 as i128)
            + (self.y.0 as i128) * (o.y.0 as i128)
            + (self.z.0 as i128) * (o.z.0 as i128)
            + (self.w.0 as i128) * (o.w.0 as i128);
        let shifted = sum >> 16;
        Fixed(if shifted > i32::MAX as i128 {
            i32::MAX
        } else if shifted < i32::MIN as i128 {
            i32::MIN
        } else {
            shifted as i32
        })
    }

    pub fn length(self) -> Fixed {
        self.dot(self).sqrt()
    }

    pub fn normalize(self) -> Self {
        let len = self.length();
        if len.0 == 0 {
            return Self::ZERO;
        }
        Self {
            x: self.x.div(len),
            y: self.y.div(len),
            z: self.z.div(len),
            w: self.w.div(len),
        }
    }

    pub fn mix(self, other: Self, t: Fixed) -> Self {
        self.add(other.sub(self).mul(Self::splat(t)))
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Component {
    X,
    Y,
    Z,
    W,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ShaderStage {
    Vertex = 0,
    Fragment = 1,
    Compute = 2,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum InputKind {
    #[default]
    Position = 0,
    Normal = 1,
    Uv = 2,
    Color = 3,
    Backdrop = 4,
    LocalCoord = 5,
    Instance = 6,
    WorkgroupId = 7,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct InputDecl {
    pub kind: InputKind,
    pub components: u8,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ShaderOp {
    Mov = 0,
    Add = 1,
    Sub = 2,
    Mul = 3,
    Mad = 4,
    Min = 5,
    Max = 6,
    Dot = 7,
    Normalize = 8,
    Sqrt = 9,
    Mix = 10,
    Sample2D = 11,
    SdfRoundRect = 12,
}

impl ShaderOp {
    pub const fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Mov,
            1 => Self::Add,
            2 => Self::Sub,
            3 => Self::Mul,
            4 => Self::Mad,
            5 => Self::Min,
            6 => Self::Max,
            7 => Self::Dot,
            8 => Self::Normalize,
            9 => Self::Sqrt,
            10 => Self::Mix,
            11 => Self::Sample2D,
            12 => Self::SdfRoundRect,
            _ => return None,
        })
    }

    /// Number of source operands consumed by the operation.
    pub const fn arity(self) -> u8 {
        match self {
            Self::Mov | Self::Normalize | Self::Sqrt => 1,
            Self::Add
            | Self::Sub
            | Self::Mul
            | Self::Min
            | Self::Max
            | Self::Dot
            | Self::Sample2D => 2,
            Self::Mad | Self::SdfRoundRect | Self::Mix => 3,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Register(u8),
    Input(u8),
    Constant(Vec4),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub op: ShaderOp,
    pub dst: u8,
    pub a: Source,
    pub b: Source,
    pub c: Source,
}

impl Instruction {
    pub const NOP: Self = Self {
        op: ShaderOp::Mov,
        dst: 0,
        a: Source::Constant(Vec4::ZERO),
        b: Source::Constant(Vec4::ZERO),
        c: Source::Constant(Vec4::ZERO),
    };

    pub const fn new(op: ShaderOp, dst: u8, a: Source, b: Source, c: Source) -> Self {
        Self { op, dst, a, b, c }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct ShaderProgram {
    pub stage: ShaderStage,
    pub inputs: [InputDecl; MAX_SHADER_INPUTS],
    pub input_count: u8,
    pub texture_count: u8,
    pub instructions: [Instruction; MAX_SHADER_INSTRUCTIONS],
    pub instruction_count: u16,
    pub output: u8,
}

impl ShaderProgram {
    pub const fn new(stage: ShaderStage) -> Self {
        Self {
            stage,
            inputs: [InputDecl {
                kind: InputKind::Position,
                components: 4,
            }; MAX_SHADER_INPUTS],
            input_count: 0,
            texture_count: 0,
            instructions: [Instruction::NOP; MAX_SHADER_INSTRUCTIONS],
            instruction_count: 0,
            output: 0,
        }
    }

    pub fn add_input(&mut self, kind: InputKind, components: u8) -> Result<u8, ShaderError> {
        if (self.input_count as usize) >= MAX_SHADER_INPUTS {
            return Err(ShaderError::TooManyInputs);
        }
        if components == 0 || components > 4 {
            return Err(ShaderError::InvalidInput);
        }
        let index = self.input_count;
        self.inputs[index as usize] = InputDecl { kind, components };
        self.input_count += 1;
        Ok(index)
    }

    pub fn add_texture(&mut self) -> Result<u8, ShaderError> {
        if self.texture_count as usize >= MAX_SHADER_TEXTURES {
            return Err(ShaderError::TooManyTextures);
        }
        let slot = self.texture_count;
        self.texture_count += 1;
        Ok(slot)
    }

    pub fn push(&mut self, instruction: Instruction) -> Result<(), ShaderError> {
        if self.instruction_count as usize >= MAX_SHADER_INSTRUCTIONS {
            return Err(ShaderError::TooManyInstructions);
        }
        self.instructions[self.instruction_count as usize] = instruction;
        self.instruction_count += 1;
        Ok(())
    }

    pub fn set_output(&mut self, register: u8) {
        self.output = register;
    }

    pub fn validate(&self) -> Result<(), ShaderError> {
        if self.instruction_count == 0 {
            return Err(ShaderError::Empty);
        }
        if self.instruction_count as usize > MAX_SHADER_INSTRUCTIONS {
            return Err(ShaderError::TooManyInstructions);
        }
        if self.input_count as usize > MAX_SHADER_INPUTS
            || self.texture_count as usize > MAX_SHADER_TEXTURES
        {
            return Err(ShaderError::InvalidInput);
        }
        if self.output == 0 || self.output as usize >= MAX_SHADER_TEMPS {
            return Err(ShaderError::InvalidOutput);
        }

        let mut written = 0u32;
        for (index, instruction) in self.instructions[..self.instruction_count as usize]
            .iter()
            .enumerate()
        {
            let dst = instruction.dst as usize;
            if dst == 0 || dst >= MAX_SHADER_TEMPS {
                return Err(ShaderError::InvalidRegister(instruction.dst));
            }
            if written & (1 << dst) != 0 {
                return Err(ShaderError::RegisterWrittenTwice(instruction.dst));
            }
            self.validate_source(instruction.a, written)?;
            if ShaderOp::arity(instruction.op) >= 2 {
                self.validate_source(instruction.b, written)?;
            }
            if ShaderOp::arity(instruction.op) >= 3 {
                self.validate_source(instruction.c, written)?;
            }
            match instruction.op {
                ShaderOp::Sample2D => {
                    if self.stage != ShaderStage::Fragment {
                        return Err(ShaderError::StageViolation);
                    }
                    let Source::Constant(slot) = instruction.b else {
                        return Err(ShaderError::InvalidTextureSlot);
                    };
                    if slot.x.0 < 0 || slot.x.0 as usize >= self.texture_count as usize {
                        return Err(ShaderError::InvalidTextureSlot);
                    }
                }
                ShaderOp::SdfRoundRect if self.stage != ShaderStage::Fragment => {
                    return Err(ShaderError::StageViolation);
                }
                _ => {}
            }
            written |= 1 << dst;
            if index + 1 == self.instruction_count as usize && dst != self.output as usize {
                return Err(ShaderError::OutputNotLast);
            }
        }
        if written & (1 << self.output) == 0 {
            return Err(ShaderError::InvalidOutput);
        }
        Ok(())
    }

    fn validate_source(&self, source: Source, written: u32) -> Result<(), ShaderError> {
        match source {
            Source::Register(reg) => {
                if reg == 0 || reg as usize >= MAX_SHADER_TEMPS {
                    Err(ShaderError::InvalidRegister(reg))
                } else if written & (1 << reg) == 0 {
                    Err(ShaderError::ReadBeforeWrite(reg))
                } else {
                    Ok(())
                }
            }
            Source::Input(index) => {
                if index >= self.input_count {
                    Err(ShaderError::InvalidInputIndex(index))
                } else {
                    Ok(())
                }
            }
            Source::Constant(_) => Ok(()),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShaderError {
    Empty,
    TooManyInstructions,
    TooManyInputs,
    TooManyTextures,
    InvalidInput,
    InvalidInputIndex(u8),
    InvalidRegister(u8),
    RegisterWrittenTwice(u8),
    ReadBeforeWrite(u8),
    InvalidOutput,
    OutputNotLast,
    InvalidTextureSlot,
    StageViolation,
    UnknownOpcode,
    TextureUnavailable,
    HardwareBackendUnavailable,
}

pub trait ShaderEnvironment {
    fn input(&self, index: u8) -> Vec4;
    fn sample_2d(&self, slot: u8, uv: Vec4) -> Option<Vec4>;
}

/// Pure operations shared by the interpreter and the optimizer.  Texture
/// sampling is excluded because it depends on the execution environment.
pub fn eval_arithmetic(op: ShaderOp, a: Vec4, b: Vec4, c: Vec4) -> Option<Vec4> {
    Some(match op {
        ShaderOp::Mov => a,
        ShaderOp::Add => a.add(b),
        ShaderOp::Sub => a.sub(b),
        ShaderOp::Mul => a.mul(b),
        ShaderOp::Mad => a.mad(b, c),
        ShaderOp::Min => a.min(b),
        ShaderOp::Max => a.max(b),
        ShaderOp::Dot => Vec4::splat(a.dot(b)),
        ShaderOp::Normalize => a.normalize(),
        ShaderOp::Sqrt => Vec4 {
            x: a.x.sqrt(),
            y: a.y.sqrt(),
            z: a.z.sqrt(),
            w: a.w.sqrt(),
        },
        ShaderOp::Mix => a.mix(b, c.x),
        ShaderOp::SdfRoundRect => {
            // a = local position, b = half extents, c.x = corner radius.
            let q = a.abs().sub(b).add(Vec4::splat(c.x));
            let outside = q.max(Vec4::ZERO);
            let inside = q.x.max(q.y).min(Fixed::ZERO);
            let distance = inside.add(outside.x.max(outside.y)).sub(c.x);
            Vec4::splat(distance)
        }
        ShaderOp::Sample2D => return None,
    })
}

/// Resolve a source through copy-propagation aliases.  Chains are bounded by
/// the register file size.
fn resolve_source(mut source: Source, aliases: &[Source; MAX_SHADER_TEMPS]) -> Source {
    for _ in 0..MAX_SHADER_TEMPS {
        match source {
            Source::Register(register) if (register as usize) < MAX_SHADER_TEMPS => {
                source = aliases[register as usize];
            }
            _ => break,
        }
    }
    source
}

/// Portable IR optimizer: constant folding, copy propagation and dead-code
/// elimination.  It preserves the output register and validates its result.
pub fn optimize(program: &ShaderProgram) -> Result<ShaderProgram, ShaderError> {
    program.validate()?;
    let mut folded = *program;
    let mut aliases: [Source; MAX_SHADER_TEMPS] =
        core::array::from_fn(|index| Source::Register(index as u8));

    for index in 0..folded.instruction_count as usize {
        let mut instruction = folded.instructions[index];
        let arity = instruction.op.arity();
        instruction.a = resolve_source(instruction.a, &aliases);
        if arity >= 2 {
            instruction.b = resolve_source(instruction.b, &aliases);
        }
        if arity >= 3 {
            instruction.c = resolve_source(instruction.c, &aliases);
        }
        if instruction.op != ShaderOp::Sample2D {
            let a = match instruction.a {
                Source::Constant(value) => value,
                _ => Vec4::ZERO,
            };
            let b = match instruction.b {
                Source::Constant(value) => value,
                _ => Vec4::ZERO,
            };
            let c = match instruction.c {
                Source::Constant(value) => value,
                _ => Vec4::ZERO,
            };
            let all_constant = match arity {
                1 => matches!(instruction.a, Source::Constant(_)),
                2 => {
                    matches!(instruction.a, Source::Constant(_))
                        && matches!(instruction.b, Source::Constant(_))
                }
                _ => {
                    matches!(instruction.a, Source::Constant(_))
                        && matches!(instruction.b, Source::Constant(_))
                        && matches!(instruction.c, Source::Constant(_))
                }
            };
            if all_constant {
                if let Some(value) = eval_arithmetic(instruction.op, a, b, c) {
                    instruction = Instruction::new(
                        ShaderOp::Mov,
                        instruction.dst,
                        Source::Constant(value),
                        Source::Constant(Vec4::ZERO),
                        Source::Constant(Vec4::ZERO),
                    );
                }
            }
        }
        if instruction.op == ShaderOp::Mov {
            aliases[instruction.dst as usize] = instruction.a;
        }
        folded.instructions[index] = instruction;
    }

    // Backward liveness: only instructions feeding the output survive.
    let mut needed = 1u32 << folded.output;
    let mut keep = [false; MAX_SHADER_INSTRUCTIONS];
    for index in (0..folded.instruction_count as usize).rev() {
        let instruction = folded.instructions[index];
        if needed & (1 << instruction.dst) == 0 {
            continue;
        }
        keep[index] = true;
        needed &= !(1 << instruction.dst);
        let arity = instruction.op.arity();
        for source in [
            Some(instruction.a),
            (arity >= 2).then_some(instruction.b),
            (arity >= 3).then_some(instruction.c),
        ]
        .into_iter()
        .flatten()
        {
            if let Source::Register(register) = source {
                needed |= 1 << register;
            }
        }
    }

    let mut optimized = ShaderProgram::new(program.stage);
    optimized.inputs = program.inputs;
    optimized.input_count = program.input_count;
    optimized.texture_count = program.texture_count;
    optimized.output = program.output;
    for index in 0..folded.instruction_count as usize {
        if keep[index] {
            optimized.push(folded.instructions[index])?;
        }
    }
    optimized.validate()?;
    Ok(optimized)
}

pub fn execute(
    program: &ShaderProgram,
    environment: &impl ShaderEnvironment,
) -> Result<Vec4, ShaderError> {
    program.validate()?;
    let mut registers = [Vec4::ZERO; MAX_SHADER_TEMPS];
    for instruction in &program.instructions[..program.instruction_count as usize] {
        let arity = instruction.op.arity();
        let a = read_source(instruction.a, &registers, environment)?;
        let b = if arity >= 2 {
            read_source(instruction.b, &registers, environment)?
        } else {
            Vec4::ZERO
        };
        let c = if arity >= 3 {
            read_source(instruction.c, &registers, environment)?
        } else {
            Vec4::ZERO
        };
        let value = if instruction.op == ShaderOp::Sample2D {
            let slot = match instruction.b {
                Source::Constant(v) => v.x.0.clamp(0, u8::MAX as i32) as u8,
                _ => return Err(ShaderError::InvalidTextureSlot),
            };
            environment
                .sample_2d(slot, a)
                .ok_or(ShaderError::TextureUnavailable)?
        } else {
            eval_arithmetic(instruction.op, a, b, c).ok_or(ShaderError::UnknownOpcode)?
        };
        registers[instruction.dst as usize] = value;
    }
    Ok(registers[program.output as usize])
}

fn read_source(
    source: Source,
    registers: &[Vec4; MAX_SHADER_TEMPS],
    environment: &impl ShaderEnvironment,
) -> Result<Vec4, ShaderError> {
    match source {
        Source::Register(reg) => {
            if reg == 0 || reg as usize >= MAX_SHADER_TEMPS {
                Err(ShaderError::InvalidRegister(reg))
            } else {
                Ok(registers[reg as usize])
            }
        }
        Source::Input(index) => Ok(environment.input(index)),
        Source::Constant(value) => Ok(value),
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShaderTarget {
    ReferenceSoftware,
    IntelGen9,
    AdrenoA6xx,
}

#[derive(Copy, Clone, Debug)]
pub struct ShaderBinary {
    pub target: ShaderTarget,
    pub words: [u32; 256],
    pub len: u16,
    pub verified: bool,
}

/// Serialize the validated IR for the reference executor.  This is a real
/// software artifact, not a hardware instruction stream.
pub fn encode_reference(program: &ShaderProgram) -> Result<ShaderBinary, ShaderError> {
    program.validate()?;
    let mut binary = ShaderBinary {
        target: ShaderTarget::ReferenceSoftware,
        words: [0; 256],
        len: 0,
        verified: true,
    };
    binary.words[0] = 0x4133_4452; // "A3DR"
    binary.words[1] = (program.stage as u32) | ((program.instruction_count as u32) << 8);
    binary.words[2] = program.output as u32;
    let mut index = 3;
    for instruction in &program.instructions[..program.instruction_count as usize] {
        if index + 3 >= binary.words.len() {
            return Err(ShaderError::TooManyInstructions);
        }
        binary.words[index] = ((instruction.op as u32) << 24) | ((instruction.dst as u32) << 16);
        binary.words[index + 1] = encode_source(instruction.a);
        binary.words[index + 2] = encode_source(instruction.b);
        binary.words[index + 3] = encode_source(instruction.c);
        index += 4;
    }
    binary.len = index as u16;
    Ok(binary)
}

fn encode_source(source: Source) -> u32 {
    match source {
        Source::Register(reg) => reg as u32,
        Source::Input(index) => 0x1000_0000 | index as u32,
        Source::Constant(_v) => 0x2000_0000,
    }
}

/// Hardware code generation is a separate, verified deliverable.  Returning a
/// structured unavailability is preferable to emitting unverified vendor
/// instructions that could hang or corrupt the GPU.
pub fn compile_hardware(
    program: &ShaderProgram,
    target: ShaderTarget,
) -> Result<ShaderBinary, ShaderError> {
    program.validate()?;
    match target {
        ShaderTarget::ReferenceSoftware => encode_reference(program),
        ShaderTarget::IntelGen9 | ShaderTarget::AdrenoA6xx => {
            Err(ShaderError::HardwareBackendUnavailable)
        }
    }
}

/// A small library of portable programs used by the compositor contract.
pub mod library {
    use super::*;

    /// Solid color output: `color` input 0.
    pub fn solid_color(stage: ShaderStage) -> ShaderProgram {
        let mut p = ShaderProgram::new(stage);
        let _ = p.add_input(InputKind::Color, 4);
        let _ = p.push(Instruction::new(
            ShaderOp::Mov,
            1,
            Source::Input(0),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ));
        p.set_output(1);
        p
    }

    /// Backdrop-tinted glass composite: `backdrop * tint + highlight`.
    pub fn glass_tint() -> ShaderProgram {
        let mut p = ShaderProgram::new(ShaderStage::Fragment);
        let _ = p.add_input(InputKind::Backdrop, 4);
        let _ = p.add_input(InputKind::Color, 4);
        let _ = p.push(Instruction::new(
            ShaderOp::Mul,
            1,
            Source::Input(0),
            Source::Input(1),
            Source::Constant(Vec4::ZERO),
        ));
        let _ = p.push(Instruction::new(
            ShaderOp::Add,
            2,
            Source::Register(1),
            Source::Constant(Vec4::new(HALF / 8, HALF / 8, HALF / 8, 0)),
            Source::Constant(Vec4::ZERO),
        ));
        p.set_output(2);
        p
    }

    /// Antialiased rounded rectangle coverage.
    pub fn rounded_rect() -> ShaderProgram {
        let mut p = ShaderProgram::new(ShaderStage::Fragment);
        let _ = p.add_input(InputKind::LocalCoord, 4);
        let _ = p.push(Instruction::new(
            ShaderOp::SdfRoundRect,
            1,
            Source::Input(0),
            Source::Constant(Vec4::new(ONE / 2, ONE / 2, 0, 0)),
            Source::Constant(Vec4::new(ONE / 8, 0, 0, 0)),
        ));
        // coverage = clamp(0.5 - distance, 0, 1)
        let _ = p.push(Instruction::new(
            ShaderOp::Sub,
            2,
            Source::Constant(Vec4::splat(Fixed(HALF))),
            Source::Register(1),
            Source::Constant(Vec4::ZERO),
        ));
        let _ = p.push(Instruction::new(
            ShaderOp::Min,
            3,
            Source::Register(2),
            Source::Constant(Vec4::splat(Fixed::ONE)),
            Source::Constant(Vec4::ZERO),
        ));
        let _ = p.push(Instruction::new(
            ShaderOp::Max,
            4,
            Source::Register(3),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ));
        p.set_output(4);
        p
    }

    /// Five-tap separable Gaussian blur along the U axis of texture 0.
    pub fn gaussian_blur_5tap() -> ShaderProgram {
        let mut p = ShaderProgram::new(ShaderStage::Fragment);
        let _ = p.add_input(InputKind::Uv, 4);
        let _ = p.add_texture();
        let weights = [ONE / 16, ONE / 4, 3 * ONE / 8, ONE / 4, ONE / 16];
        let offsets = [-2, -1, 0, 1, 2];
        let _ = p.push(Instruction::new(
            ShaderOp::Sample2D,
            1,
            Source::Input(0),
            Source::Constant(Vec4::new(0, 0, 0, 0)),
            Source::Constant(Vec4::ZERO),
        ));
        // Seed the accumulator with the center tap multiplied by its weight.
        let _ = p.push(Instruction::new(
            ShaderOp::Mul,
            2,
            Source::Register(1),
            Source::Constant(Vec4::splat(Fixed(weights[2]))),
            Source::Constant(Vec4::ZERO),
        ));
        let mut dst = 3u8;
        let mut last = 2u8;
        for i in 0..5 {
            if i == 2 {
                continue;
            }
            let offset = Vec4::new(offsets[i] * (ONE / 64), 0, 0, 0);
            let _ = p.push(Instruction::new(
                ShaderOp::Add,
                dst,
                Source::Input(0),
                Source::Constant(offset),
                Source::Constant(Vec4::ZERO),
            ));
            let uv = dst;
            dst = dst.wrapping_add(1);
            let _ = p.push(Instruction::new(
                ShaderOp::Sample2D,
                dst,
                Source::Register(uv),
                Source::Constant(Vec4::new(0, 0, 0, 0)),
                Source::Constant(Vec4::ZERO),
            ));
            let sample = dst;
            dst = dst.wrapping_add(1);
            let _ = p.push(Instruction::new(
                ShaderOp::Mad,
                dst,
                Source::Register(sample),
                Source::Constant(Vec4::splat(Fixed(weights[i]))),
                Source::Register(last),
            ));
            last = dst;
            dst = dst.wrapping_add(1);
        }
        p.set_output(last);
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Env {
        inputs: [Vec4; MAX_SHADER_INPUTS],
        texture: Option<Vec4>,
    }

    impl ShaderEnvironment for Env {
        fn input(&self, index: u8) -> Vec4 {
            self.inputs[index as usize]
        }

        fn sample_2d(&self, _slot: u8, _uv: Vec4) -> Option<Vec4> {
            self.texture
        }
    }

    fn env() -> Env {
        Env {
            inputs: [Vec4::ZERO; MAX_SHADER_INPUTS],
            texture: Some(Vec4::new(ONE, HALF, 0, ONE)),
        }
    }

    #[test]
    fn fixed_point_math_is_deterministic() {
        assert_eq!(
            Fixed::from_int(2).mul(Fixed::from_int(3)),
            Fixed::from_int(6)
        );
        assert_eq!(
            Fixed::from_int(7).div(Fixed::from_int(2)),
            Fixed(3 * ONE + HALF)
        );
        assert_eq!(Fixed::from_int(9).sqrt(), Fixed::from_int(3));
        assert_eq!(Fixed::from_int(-1).sqrt(), Fixed::ZERO);
        assert_eq!(Fixed::from_int(1).div(Fixed::ZERO), Fixed::ZERO);
    }

    #[test]
    fn fixed_point_extremes_saturate_instead_of_wrapping() {
        assert_eq!(Fixed::from_int(32767), Fixed(32767 << 16));
        assert_eq!(Fixed::from_int(32768), Fixed(i32::MAX));
        assert_eq!(Fixed::from_int(i32::MAX), Fixed(i32::MAX));
        assert_eq!(Fixed::from_int(-32768), Fixed(i32::MIN));
        assert_eq!(Fixed::from_int(-65536), Fixed(i32::MIN));
        assert_eq!(Fixed(i32::MIN).abs(), Fixed(i32::MAX));
        let big = Vec4::new(i32::MAX, i32::MAX, i32::MAX, i32::MAX);
        assert_eq!(big.dot(big), Fixed(i32::MAX));
    }

    #[test]
    fn mix_consumes_three_sources() {
        assert_eq!(ShaderOp::Mix.arity(), 3);
        let a = Vec4::ZERO;
        let b = Vec4::splat(Fixed::ONE);
        let t = Vec4::new(HALF, 0, 0, 0);
        assert_eq!(
            eval_arithmetic(ShaderOp::Mix, a, b, t),
            Some(Vec4::splat(Fixed(HALF)))
        );
    }

    #[test]
    fn vector_dot_and_normalize() {
        let v = Vec4::new(3 * ONE, 4 * ONE, 0, 0);
        assert_eq!(v.length(), Fixed::from_int(5));
        assert_eq!(v.dot(v), Fixed::from_int(25));
        let n = v.normalize();
        assert_eq!(n.x, Fixed::from_ratio(3, 5));
    }

    #[test]
    fn valid_program_executes() {
        let p = library::solid_color(ShaderStage::Fragment);
        let mut e = env();
        e.inputs[0] = Vec4::new(ONE, HALF, 0, ONE);
        assert_eq!(execute(&p, &e), Ok(Vec4::new(ONE, HALF, 0, ONE)));
    }

    #[test]
    fn read_before_write_is_rejected() {
        let mut p = ShaderProgram::new(ShaderStage::Fragment);
        p.push(Instruction::new(
            ShaderOp::Add,
            1,
            Source::Register(2),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ))
        .unwrap();
        p.set_output(1);
        assert_eq!(p.validate(), Err(ShaderError::ReadBeforeWrite(2)));
    }

    #[test]
    fn duplicate_write_is_rejected() {
        let mut p = ShaderProgram::new(ShaderStage::Fragment);
        p.push(Instruction::new(
            ShaderOp::Mov,
            1,
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ))
        .unwrap();
        p.push(Instruction::new(
            ShaderOp::Mov,
            1,
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ))
        .unwrap();
        p.set_output(1);
        assert_eq!(p.validate(), Err(ShaderError::RegisterWrittenTwice(1)));
    }

    #[test]
    fn output_must_be_last() {
        let mut p = ShaderProgram::new(ShaderStage::Fragment);
        p.push(Instruction::new(
            ShaderOp::Mov,
            1,
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ))
        .unwrap();
        p.push(Instruction::new(
            ShaderOp::Mov,
            2,
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
            Source::Constant(Vec4::ZERO),
        ))
        .unwrap();
        p.set_output(1);
        assert_eq!(p.validate(), Err(ShaderError::OutputNotLast));
    }

    #[test]
    fn texture_sampling_requires_fragment_stage() {
        let mut p = ShaderProgram::new(ShaderStage::Vertex);
        let _ = p.add_input(InputKind::Uv, 4);
        let _ = p.add_texture();
        p.push(Instruction::new(
            ShaderOp::Sample2D,
            1,
            Source::Input(0),
            Source::Constant(Vec4::new(0, 0, 0, 0)),
            Source::Constant(Vec4::ZERO),
        ))
        .unwrap();
        p.set_output(1);
        assert_eq!(p.validate(), Err(ShaderError::StageViolation));
    }

    #[test]
    fn invalid_texture_slot_is_rejected() {
        let mut p = ShaderProgram::new(ShaderStage::Fragment);
        let _ = p.add_input(InputKind::Uv, 4);
        let _ = p.add_texture();
        p.push(Instruction::new(
            ShaderOp::Sample2D,
            1,
            Source::Input(0),
            Source::Constant(Vec4::new(1, 0, 0, 0)),
            Source::Constant(Vec4::ZERO),
        ))
        .unwrap();
        p.set_output(1);
        assert_eq!(p.validate(), Err(ShaderError::InvalidTextureSlot));
    }

    #[test]
    fn rounded_rect_center_is_inside() {
        let p = library::rounded_rect();
        let mut e = env();
        e.inputs[0] = Vec4::new(0, 0, 0, 0);
        let out = execute(&p, &e).unwrap();
        assert_eq!(out.x, Fixed::ONE);
    }

    #[test]
    fn glass_tint_composites() {
        let p = library::glass_tint();
        let mut e = env();
        e.inputs[0] = Vec4::new(HALF, HALF, HALF, ONE);
        e.inputs[1] = Vec4::new(HALF, HALF, HALF, ONE);
        let out = execute(&p, &e).unwrap();
        assert_eq!(out.x, Fixed::from_ratio(5, 16));
    }

    #[test]
    fn blur_program_is_valid_and_samples_texture() {
        let p = library::gaussian_blur_5tap();
        assert_eq!(p.validate(), Ok(()));
        let out = execute(&p, &env()).unwrap();
        // A constant texture must survive a normalized blur kernel.
        assert!((out.x.0 - ONE).abs() <= 2);
        assert!((out.y.0 - HALF).abs() <= 2);
        assert!((out.w.0 - ONE).abs() <= 2);
    }

    #[test]
    fn reference_binary_is_marked_software_and_is_not_vendor_code() {
        let p = library::solid_color(ShaderStage::Fragment);
        let bin = encode_reference(&p).unwrap();
        assert_eq!(bin.target, ShaderTarget::ReferenceSoftware);
        assert!(bin.verified);
        assert_eq!(bin.words[0], 0x4133_4452);
        assert_eq!(
            compile_hardware(&p, ShaderTarget::IntelGen9).unwrap_err(),
            ShaderError::HardwareBackendUnavailable
        );
        assert_eq!(
            compile_hardware(&p, ShaderTarget::AdrenoA6xx).unwrap_err(),
            ShaderError::HardwareBackendUnavailable
        );
    }

    #[test]
    fn optimizer_folds_propagates_and_eliminates_dead_code() {
        let mut program = ShaderProgram::new(ShaderStage::Fragment);
        program
            .push(Instruction::new(
                ShaderOp::Mov,
                1,
                Source::Constant(Vec4::new(2 * ONE, 0, 0, 0)),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program
            .push(Instruction::new(
                ShaderOp::Mov,
                2,
                Source::Constant(Vec4::new(3 * ONE, 0, 0, 0)),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program
            .push(Instruction::new(
                ShaderOp::Add,
                3,
                Source::Register(1),
                Source::Register(2),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program
            .push(Instruction::new(
                ShaderOp::Mov,
                5,
                Source::Constant(Vec4::new(99 * ONE, 0, 0, 0)),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program
            .push(Instruction::new(
                ShaderOp::Mov,
                4,
                Source::Register(3),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        program.set_output(4);
        let optimized = optimize(&program).unwrap();
        assert_eq!(optimized.instruction_count, 1);
        assert_eq!(optimized.instructions[0].dst, 4);
        assert_eq!(
            optimized.instructions[0].a,
            Source::Constant(Vec4::new(5 * ONE, 0, 0, 0))
        );
        let env = Env {
            inputs: [Vec4::ZERO; MAX_SHADER_INPUTS],
            texture: None,
        };
        assert_eq!(execute(&program, &env), execute(&optimized, &env));
    }

    #[test]
    fn optimizer_keeps_texture_sampling_and_rejects_invalid_ir() {
        let blur = library::gaussian_blur_5tap();
        let optimized = optimize(&blur).unwrap();
        assert!(
            optimized.instructions[..optimized.instruction_count as usize]
                .iter()
                .any(|i| i.op == ShaderOp::Sample2D)
        );
        let empty = ShaderProgram::new(ShaderStage::Fragment);
        assert!(optimize(&empty).is_err());
    }

    #[test]
    fn empty_program_is_rejected() {
        let p = ShaderProgram::new(ShaderStage::Fragment);
        assert_eq!(p.validate(), Err(ShaderError::Empty));
    }
}
