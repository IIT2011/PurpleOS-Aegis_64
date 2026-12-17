//! Deterministic adversarial/property tests for the security-sensitive
//! validators.  These are not an external audit; they are reproducible
//! evidence that malformed input is rejected without panics or invariant
//! corruption.

use aegis3d::abi::{BufferId, Handle, StatusCode};
use aegis3d::command::{checksum, Command, CommandBuffer, ResourceValidator};
use aegis3d::memory::{usage, BufferDesc, GpuMemoryManager, MemoryClass, MemoryConfig};
use aegis3d::shader::{
    execute, InputKind, Instruction, ShaderEnvironment, ShaderOp, ShaderProgram, ShaderStage,
    Source, Vec4, MAX_SHADER_INPUTS,
};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn below(&mut self, limit: u32) -> u32 {
        if limit == 0 {
            0
        } else {
            (self.next() >> 32) as u32 % limit
        }
    }

    fn i32(&mut self) -> i32 {
        self.next() as i32
    }
}

#[test]
fn randomized_memory_operations_preserve_all_invariants() {
    let config = MemoryConfig {
        va_base: 0x1000_0000,
        va_size: 1024 * 1024,
        max_total_bytes: 512 * 1024,
        max_owner_bytes: 128 * 1024,
        max_owner_buffers: 16,
    };
    let mut manager = GpuMemoryManager::new(config).unwrap();
    let mut rng = Rng::new(0xA3D3_0001);
    let mut live: Vec<(Handle, BufferId, u64)> = Vec::new();

    for _step in 0..3000 {
        let should_allocate = live.len() < 32 && rng.below(3) != 0;
        if should_allocate {
            let owner = Handle(1 + rng.below(4));
            let size = 1 + rng.below(16 * 1024) as u64;
            let desc = BufferDesc::new(
                size,
                if rng.below(2) == 0 {
                    usage::VERTEX
                } else {
                    usage::RENDER_TARGET | usage::TRANSFER_DST
                },
                if rng.below(2) == 0 {
                    MemoryClass::Shared
                } else {
                    MemoryClass::System
                },
            );
            match manager.allocate(owner, desc) {
                Ok(id) => {
                    let object = manager.get(owner, id).unwrap();
                    assert_eq!(object.gpu_address % 4096, 0);
                    assert!(object.size >= size);
                    live.push((owner, id, object.size));
                }
                Err(code) => assert!(matches!(
                    code,
                    StatusCode::QuotaExceeded | StatusCode::OutOfRange | StatusCode::OutOfMemory
                )),
            }
        } else if !live.is_empty() {
            let index = rng.below(live.len() as u32) as usize;
            let (owner, id, _) = live.swap_remove(index);
            match manager.free(owner, id) {
                Ok(()) => {}
                Err(StatusCode::Busy) => live.push((owner, id, 0)),
                Err(code) => panic!("unexpected free failure: {code:?}"),
            }
        }

        let stats = manager.stats();
        assert_eq!(stats.buffers as usize, live.len());
        let live_bytes: u64 = live
            .iter()
            .filter_map(|(owner, id, _)| manager.get(*owner, *id).ok())
            .map(|b| b.size)
            .sum();
        assert_eq!(stats.bytes_allocated, live_bytes);
        for owner in 1..=4 {
            let handle = Handle(owner);
            let expected: u64 = live
                .iter()
                .filter(|(o, _, _)| *o == handle)
                .filter_map(|(o, id, _)| manager.get(*o, *id).ok())
                .map(|b| b.size)
                .sum();
            assert_eq!(manager.owner_bytes(handle), expected);
        }
        for a in 0..live.len() {
            for b in (a + 1)..live.len() {
                let (oa, ia, _) = live[a];
                let (ob, ib, _) = live[b];
                let Some(ba) = manager.get(oa, ia).ok() else {
                    continue;
                };
                let Some(bb) = manager.get(ob, ib).ok() else {
                    continue;
                };
                assert!(
                    ba.gpu_address + ba.size <= bb.gpu_address
                        || bb.gpu_address + bb.size <= ba.gpu_address,
                    "overlapping GPU VA ranges"
                );
            }
        }
    }

    for owner in 1..=4 {
        manager.release_owner(Handle(owner));
    }
    assert_eq!(manager.stats().buffers, 0);
    assert_eq!(manager.stats().bytes_allocated, 0);
    assert_eq!(manager.stats().gpu_va_used, 0);
}

struct StrictValidator {
    valid: BufferId,
}

impl ResourceValidator for StrictValidator {
    fn validate_buffer(
        &mut self,
        _owner: Handle,
        id: BufferId,
        offset: u64,
        length: u64,
        _write: bool,
    ) -> Result<(), StatusCode> {
        if id != self.valid {
            return Err(StatusCode::InvalidHandle);
        }
        if offset.checked_add(length).is_none_or(|end| end > 4096) {
            return Err(StatusCode::OutOfRange);
        }
        Ok(())
    }

    fn validate_pipeline(
        &mut self,
        _owner: Handle,
        _id: aegis3d::abi::PipelineId,
    ) -> Result<(), StatusCode> {
        Ok(())
    }

    fn validate_surface(
        &mut self,
        _owner: Handle,
        _id: aegis3d::abi::SurfaceId,
    ) -> Result<(), StatusCode> {
        Ok(())
    }
}

#[test]
fn randomized_command_records_never_escape_validation() {
    let mut rng = Rng::new(0xA3D3_0002);
    let owner = Handle(7);
    for _program in 0..300 {
        let mut buffer = CommandBuffer::new(owner);
        let count = rng.below(32);
        for _ in 0..count {
            let command = Command {
                op: rng.below(20),
                resource: rng.below(4),
                aux: rng.below(4),
                flags: rng.next() as u32,
                offset: rng.next(),
                length: rng.next(),
                a: rng.next() as u32,
                b: rng.next() as u32,
                c: rng.next() as u32,
                d: rng.next() as u32,
            };
            let _ = buffer.push(owner, command);
        }
        let _ = checksum(buffer.commands());
        let mut validator = StrictValidator { valid: Handle(1) };
        match buffer.validate(owner, &mut validator) {
            Ok(_) | Err(_) => {}
        }
    }
}

struct ShaderEnv {
    inputs: [Vec4; MAX_SHADER_INPUTS],
    texture: Vec4,
}

impl ShaderEnvironment for ShaderEnv {
    fn input(&self, index: u8) -> Vec4 {
        self.inputs
            .get(index as usize)
            .copied()
            .unwrap_or(Vec4::ZERO)
    }

    fn sample_2d(&self, _slot: u8, _uv: Vec4) -> Option<Vec4> {
        Some(self.texture)
    }
}

fn random_source(rng: &mut Rng, input_count: u8) -> Source {
    match rng.below(3) {
        0 => Source::Register(rng.below(32) as u8),
        1 if input_count != 0 => Source::Input(rng.below(input_count as u32) as u8),
        1 => Source::Register(rng.below(32) as u8),
        _ => Source::Constant(Vec4::new(rng.i32(), rng.i32(), rng.i32(), rng.i32())),
    }
}

#[test]
fn randomized_shader_ir_never_panics() {
    let mut rng = Rng::new(0xA3D3_0003);
    for _program in 0..1000 {
        let stage = match rng.below(3) {
            0 => ShaderStage::Vertex,
            1 => ShaderStage::Fragment,
            _ => ShaderStage::Compute,
        };
        let mut program = ShaderProgram::new(stage);
        let input_count = rng.below(5) as u8;
        for _ in 0..input_count {
            let kind = match rng.below(8) {
                0 => InputKind::Position,
                1 => InputKind::Normal,
                2 => InputKind::Uv,
                3 => InputKind::Color,
                4 => InputKind::Backdrop,
                5 => InputKind::LocalCoord,
                6 => InputKind::Instance,
                _ => InputKind::WorkgroupId,
            };
            let _ = program.add_input(kind, 1 + rng.below(4) as u8);
        }
        let textures = rng.below(3);
        for _ in 0..textures {
            let _ = program.add_texture();
        }
        let instructions = rng.below(20);
        for _ in 0..instructions {
            let op = ShaderOp::from_u8(rng.below(13) as u8).unwrap();
            let _ = program.push(Instruction::new(
                op,
                rng.below(32) as u8,
                random_source(&mut rng, input_count),
                random_source(&mut rng, input_count),
                random_source(&mut rng, input_count),
            ));
        }
        program.set_output(rng.below(32) as u8);
        if program.validate().is_ok() {
            let env = ShaderEnv {
                inputs: [Vec4::new(rng.i32(), rng.i32(), rng.i32(), rng.i32()); MAX_SHADER_INPUTS],
                texture: Vec4::new(rng.i32(), rng.i32(), rng.i32(), rng.i32()),
            };
            let _ = execute(&program, &env);
        }
    }
}
