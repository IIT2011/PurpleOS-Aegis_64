//! Command buffers, validation and fences.
//!
//! Applications never hand hardware packets to the GPU.  They build a small,
//! typed command stream; the trusted service validates every resource handle,
//! owner, offset and count before a backend can see it.

use crate::abi::{BufferId, ContextId, Handle, PipelineId, StatusCode, SurfaceId};

pub const MAX_COMMANDS: usize = 128;
pub const MAX_FENCES: usize = 128;
/// ABI stride of `raster::RasterVertex` (position, color, uv as vec4).
pub const SOFTWARE_VERTEX_STRIDE: u64 = core::mem::size_of::<crate::raster::RasterVertex>() as u64;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum CommandOp {
    Nop = 0,
    BindVertexBuffer = 1,
    BindIndexBuffer = 2,
    BindUniformBuffer = 3,
    BindTexture = 4,
    SetPipeline = 5,
    Draw = 6,
    Dispatch = 7,
    CopyBuffer = 8,
    FillBuffer = 9,
    Present = 10,
    Signal = 11,
}

impl CommandOp {
    pub const fn from_u32(value: u32) -> Option<Self> {
        Some(match value {
            0 => Self::Nop,
            1 => Self::BindVertexBuffer,
            2 => Self::BindIndexBuffer,
            3 => Self::BindUniformBuffer,
            4 => Self::BindTexture,
            5 => Self::SetPipeline,
            6 => Self::Draw,
            7 => Self::Dispatch,
            8 => Self::CopyBuffer,
            9 => Self::FillBuffer,
            10 => Self::Present,
            11 => Self::Signal,
            _ => return None,
        })
    }
}

/// A fixed-layout command.  `resource` and `aux` are opaque ABI handles; the
/// validator is the only component allowed to interpret them.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Command {
    pub op: u32,
    pub resource: u32,
    pub aux: u32,
    pub flags: u32,
    pub offset: u64,
    pub length: u64,
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub d: u32,
}

impl Command {
    pub const fn new(op: CommandOp) -> Self {
        Self {
            op: op as u32,
            resource: 0,
            aux: 0,
            flags: 0,
            offset: 0,
            length: 0,
            a: 0,
            b: 0,
            c: 0,
            d: 0,
        }
    }

    pub const fn bind_vertex(buffer: BufferId, offset: u64, length: u64) -> Self {
        Self {
            op: CommandOp::BindVertexBuffer as u32,
            resource: buffer.0,
            offset,
            length,
            ..Self::new(CommandOp::BindVertexBuffer)
        }
    }

    pub const fn bind_index(buffer: BufferId, offset: u64, length: u64) -> Self {
        Self {
            op: CommandOp::BindIndexBuffer as u32,
            resource: buffer.0,
            offset,
            length,
            ..Self::new(CommandOp::BindIndexBuffer)
        }
    }

    pub const fn bind_uniform(buffer: BufferId, offset: u64, length: u64, slot: u32) -> Self {
        Self {
            op: CommandOp::BindUniformBuffer as u32,
            resource: buffer.0,
            offset,
            length,
            a: slot,
            ..Self::new(CommandOp::BindUniformBuffer)
        }
    }

    pub const fn bind_texture(buffer: BufferId, slot: u32, format: u32) -> Self {
        Self {
            op: CommandOp::BindTexture as u32,
            resource: buffer.0,
            a: slot,
            b: format,
            ..Self::new(CommandOp::BindTexture)
        }
    }

    pub const fn set_pipeline(pipeline: PipelineId) -> Self {
        Self {
            op: CommandOp::SetPipeline as u32,
            resource: pipeline.0,
            ..Self::new(CommandOp::SetPipeline)
        }
    }

    pub const fn draw(
        vertex_buffer: BufferId,
        vertex_offset: u64,
        vertex_count: u32,
        instance_count: u32,
        target: SurfaceId,
    ) -> Self {
        Self {
            op: CommandOp::Draw as u32,
            resource: vertex_buffer.0,
            aux: target.0,
            offset: vertex_offset,
            length: (vertex_count as u64) * SOFTWARE_VERTEX_STRIDE,
            a: vertex_count,
            b: instance_count,
            c: 1,
            d: SOFTWARE_VERTEX_STRIDE as u32,
            flags: 0,
        }
    }

    pub const fn dispatch(pipeline: PipelineId, x: u32, y: u32, z: u32) -> Self {
        Self {
            op: CommandOp::Dispatch as u32,
            resource: pipeline.0,
            a: x,
            b: y,
            c: z,
            ..Self::new(CommandOp::Dispatch)
        }
    }

    pub const fn copy_buffer(
        src: BufferId,
        src_offset: u64,
        dst: BufferId,
        dst_offset: u64,
        length: u64,
    ) -> Self {
        Self {
            op: CommandOp::CopyBuffer as u32,
            resource: src.0,
            aux: dst.0,
            offset: src_offset,
            length,
            a: dst_offset as u32,
            b: (dst_offset >> 32) as u32,
            ..Self::new(CommandOp::CopyBuffer)
        }
    }

    pub const fn fill_buffer(dst: BufferId, offset: u64, length: u64, value: u32) -> Self {
        Self {
            op: CommandOp::FillBuffer as u32,
            resource: dst.0,
            offset,
            length,
            a: value,
            ..Self::new(CommandOp::FillBuffer)
        }
    }

    pub const fn present(surface: SurfaceId, x: i32, y: i32) -> Self {
        Self {
            op: CommandOp::Present as u32,
            resource: surface.0,
            a: x as u32,
            b: y as u32,
            ..Self::new(CommandOp::Present)
        }
    }

    pub const fn signal() -> Self {
        Self::new(CommandOp::Signal)
    }

    pub fn opcode(&self) -> Option<CommandOp> {
        CommandOp::from_u32(self.op)
    }
}

pub trait ResourceValidator {
    fn validate_buffer(
        &mut self,
        owner: ContextId,
        id: BufferId,
        offset: u64,
        length: u64,
        write: bool,
    ) -> Result<(), StatusCode>;
    fn validate_pipeline(&mut self, owner: ContextId, id: PipelineId) -> Result<(), StatusCode>;
    fn validate_surface(&mut self, owner: ContextId, id: SurfaceId) -> Result<(), StatusCode>;
    fn max_vertex_count(&self) -> u32 {
        1 << 20
    }
    fn max_dispatch_groups(&self) -> u32 {
        65535
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchSummary {
    pub commands: u32,
    pub draws: u32,
    pub dispatches: u32,
    pub copies: u32,
    pub presents: u32,
    pub checksum: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BufferState {
    Building = 0,
    Validated = 1,
    Submitted = 2,
    Completed = 3,
    Failed = 4,
}

#[derive(Copy, Clone, Debug)]
pub struct CommandBuffer {
    owner: ContextId,
    commands: [Command; MAX_COMMANDS],
    len: u32,
    state: BufferState,
    summary: BatchSummary,
}

impl CommandBuffer {
    pub fn new(owner: ContextId) -> Self {
        Self {
            owner,
            commands: [Command::default(); MAX_COMMANDS],
            len: 0,
            state: BufferState::Building,
            summary: BatchSummary::default(),
        }
    }

    pub const fn owner(&self) -> ContextId {
        self.owner
    }

    pub const fn len(&self) -> u32 {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn state(&self) -> BufferState {
        self.state
    }

    pub const fn summary(&self) -> BatchSummary {
        self.summary
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands[..self.len as usize]
    }

    pub fn push(&mut self, owner: ContextId, command: Command) -> Result<(), StatusCode> {
        if owner != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if self.state != BufferState::Building {
            return Err(StatusCode::InvalidState);
        }
        if self.len as usize >= MAX_COMMANDS {
            return Err(StatusCode::OutOfMemory);
        }
        if command.opcode().is_none() {
            return Err(StatusCode::InvalidArgument);
        }
        self.commands[self.len as usize] = command;
        self.len += 1;
        Ok(())
    }

    pub fn validate(
        &mut self,
        owner: ContextId,
        resources: &mut impl ResourceValidator,
    ) -> Result<BatchSummary, StatusCode> {
        if owner != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if self.state != BufferState::Building {
            return Err(StatusCode::InvalidState);
        }
        if self.len == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        let mut summary = BatchSummary::default();
        let mut pipeline_bound = false;
        for command in &self.commands[..self.len as usize] {
            validate_one(owner, command, resources, &mut summary, &mut pipeline_bound)?;
        }
        summary.checksum = checksum(&self.commands[..self.len as usize]);
        self.summary = summary;
        self.state = BufferState::Validated;
        Ok(summary)
    }

    pub fn mark_submitted(&mut self, owner: ContextId) -> Result<(), StatusCode> {
        if owner != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if self.state != BufferState::Validated {
            return Err(StatusCode::InvalidState);
        }
        self.state = BufferState::Submitted;
        Ok(())
    }

    pub fn mark_completed(&mut self, owner: ContextId) -> Result<(), StatusCode> {
        if owner != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if self.state != BufferState::Submitted {
            return Err(StatusCode::InvalidState);
        }
        self.state = BufferState::Completed;
        Ok(())
    }

    pub fn mark_failed(&mut self, owner: ContextId) -> Result<(), StatusCode> {
        if owner != self.owner {
            return Err(StatusCode::PermissionDenied);
        }
        if !matches!(self.state, BufferState::Submitted | BufferState::Validated) {
            return Err(StatusCode::InvalidState);
        }
        self.state = BufferState::Failed;
        Ok(())
    }
}

fn validate_one(
    owner: ContextId,
    command: &Command,
    resources: &mut impl ResourceValidator,
    summary: &mut BatchSummary,
    pipeline_bound: &mut bool,
) -> Result<(), StatusCode> {
    let op = command.opcode().ok_or(StatusCode::CorruptCommand)?;
    match op {
        CommandOp::Nop | CommandOp::Signal => {}
        CommandOp::BindVertexBuffer | CommandOp::BindIndexBuffer => {
            resources.validate_buffer(
                owner,
                Handle(command.resource),
                command.offset,
                command.length.max(1),
                false,
            )?;
        }
        CommandOp::BindUniformBuffer => {
            resources.validate_buffer(
                owner,
                Handle(command.resource),
                command.offset,
                command.length.max(1),
                false,
            )?;
        }
        CommandOp::BindTexture => {
            if command.a >= 32 {
                return Err(StatusCode::OutOfRange);
            }
            resources.validate_buffer(owner, Handle(command.resource), 0, 1, false)?;
        }
        CommandOp::SetPipeline => {
            resources.validate_pipeline(owner, Handle(command.resource))?;
            *pipeline_bound = true;
        }
        CommandOp::Draw => {
            if command.a == 0 || command.b == 0 || command.c == 0 {
                return Err(StatusCode::InvalidArgument);
            }
            if command.a > resources.max_vertex_count() || command.b > resources.max_vertex_count()
            {
                return Err(StatusCode::OutOfRange);
            }
            if command.d as u64 != SOFTWARE_VERTEX_STRIDE
                || command.length != (command.a as u64) * SOFTWARE_VERTEX_STRIDE
            {
                return Err(StatusCode::InvalidArgument);
            }
            resources.validate_buffer(
                owner,
                Handle(command.resource),
                command.offset,
                command.length,
                false,
            )?;
            resources.validate_surface(owner, Handle(command.aux))?;
            if !*pipeline_bound {
                return Err(StatusCode::InvalidState);
            }
            summary.draws = summary.draws.saturating_add(1);
        }
        CommandOp::Dispatch => {
            if command.a == 0 || command.b == 0 || command.c == 0 {
                return Err(StatusCode::InvalidArgument);
            }
            if command.a.max(command.b).max(command.c) > resources.max_dispatch_groups() {
                return Err(StatusCode::OutOfRange);
            }
            resources.validate_pipeline(owner, Handle(command.resource))?;
            summary.dispatches = summary.dispatches.saturating_add(1);
        }
        CommandOp::CopyBuffer => {
            let dst_offset = (command.a as u64) | ((command.b as u64) << 32);
            if command.length == 0 {
                return Err(StatusCode::InvalidArgument);
            }
            resources.validate_buffer(
                owner,
                Handle(command.resource),
                command.offset,
                command.length,
                false,
            )?;
            resources.validate_buffer(
                owner,
                Handle(command.aux),
                dst_offset,
                command.length,
                true,
            )?;
            summary.copies = summary.copies.saturating_add(1);
        }
        CommandOp::FillBuffer => {
            if command.length == 0 {
                return Err(StatusCode::InvalidArgument);
            }
            resources.validate_buffer(
                owner,
                Handle(command.resource),
                command.offset,
                command.length,
                true,
            )?;
            summary.copies = summary.copies.saturating_add(1);
        }
        CommandOp::Present => {
            resources.validate_surface(owner, Handle(command.resource))?;
            summary.presents = summary.presents.saturating_add(1);
        }
    }
    summary.commands = summary.commands.saturating_add(1);
    Ok(())
}

pub fn checksum(commands: &[Command]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for command in commands {
        for word in [
            command.op,
            command.resource,
            command.aux,
            command.flags,
            command.offset as u32,
            (command.offset >> 32) as u32,
            command.length as u32,
            (command.length >> 32) as u32,
            command.a,
            command.b,
            command.c,
            command.d,
        ] {
            for byte in word.to_le_bytes() {
                hash ^= byte as u64;
                hash = hash.wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    hash
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FenceState {
    Free = 0,
    Pending = 1,
    Completed = 2,
    TimedOut = 3,
    Faulted = 4,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Fence {
    pub id: u32,
    pub owner: ContextId,
    pub sequence: u64,
    pub state: FenceState,
    pub submitted_tick: u64,
    pub timeout_ticks: u64,
    pub completed_tick: u64,
}

pub struct FencePool {
    fences: [Option<Fence>; MAX_FENCES],
    next_id: u32,
    next_sequence: u64,
    submitted: u64,
    completed: u64,
    timed_out: u64,
}

impl FencePool {
    pub const fn new() -> Self {
        Self {
            fences: [None; MAX_FENCES],
            next_id: 1,
            next_sequence: 1,
            submitted: 0,
            completed: 0,
            timed_out: 0,
        }
    }

    pub fn submit(
        &mut self,
        owner: ContextId,
        tick: u64,
        timeout_ticks: u64,
    ) -> Result<u32, StatusCode> {
        if !owner.is_valid() || timeout_ticks == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        let slot = self
            .fences
            .iter()
            .position(|f| f.is_none())
            .ok_or(StatusCode::OutOfMemory)?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.fences[slot] = Some(Fence {
            id,
            owner,
            sequence: self.next_sequence,
            state: FenceState::Pending,
            submitted_tick: tick,
            timeout_ticks,
            completed_tick: 0,
        });
        self.next_sequence = self.next_sequence.saturating_add(1);
        self.submitted = self.submitted.saturating_add(1);
        Ok(id)
    }

    fn find(&mut self, owner: ContextId, id: u32) -> Result<&mut Fence, StatusCode> {
        let fence = self
            .fences
            .iter_mut()
            .flatten()
            .find(|f| f.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if fence.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(fence)
    }

    pub fn complete(&mut self, owner: ContextId, id: u32, tick: u64) -> Result<(), StatusCode> {
        let fence = self.find(owner, id)?;
        if fence.state != FenceState::Pending {
            return Err(StatusCode::InvalidState);
        }
        fence.state = FenceState::Completed;
        fence.completed_tick = tick;
        self.completed = self.completed.saturating_add(1);
        Ok(())
    }

    pub fn fault(&mut self, owner: ContextId, id: u32) -> Result<(), StatusCode> {
        let fence = self.find(owner, id)?;
        if fence.state != FenceState::Pending {
            return Err(StatusCode::InvalidState);
        }
        fence.state = FenceState::Faulted;
        Ok(())
    }

    pub fn poll(&mut self, owner: ContextId, id: u32, tick: u64) -> Result<FenceState, StatusCode> {
        let (state, just_timed_out) = {
            let fence = self.find(owner, id)?;
            if fence.state == FenceState::Pending
                && tick.saturating_sub(fence.submitted_tick) > fence.timeout_ticks
            {
                fence.state = FenceState::TimedOut;
                (fence.state, true)
            } else {
                (fence.state, false)
            }
        };
        if just_timed_out {
            self.timed_out = self.timed_out.saturating_add(1);
        }
        Ok(state)
    }

    pub fn release(&mut self, owner: ContextId, id: u32) -> Result<(), StatusCode> {
        let slot = self
            .fences
            .iter()
            .position(|f| f.is_some_and(|f| f.id == id))
            .ok_or(StatusCode::InvalidHandle)?;
        let fence = self.fences[slot].ok_or(StatusCode::InvalidHandle)?;
        if fence.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        if fence.state == FenceState::Pending {
            return Err(StatusCode::Busy);
        }
        self.fences[slot] = None;
        Ok(())
    }

    /// Discard every fence owned by a terminating context.  The caller must
    /// have checked that no submission still references them.
    pub fn release_owner(&mut self, owner: ContextId) -> u32 {
        let mut released = 0;
        for slot in &mut self.fences {
            if slot.is_some_and(|fence| fence.owner == owner) {
                *slot = None;
                released += 1;
            }
        }
        released
    }

    pub fn get(&self, owner: ContextId, id: u32) -> Result<Fence, StatusCode> {
        let fence = self
            .fences
            .iter()
            .flatten()
            .find(|f| f.id == id)
            .copied()
            .ok_or(StatusCode::InvalidHandle)?;
        if fence.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(fence)
    }

    pub fn pending(&self) -> usize {
        self.fences
            .iter()
            .flatten()
            .filter(|f| f.state == FenceState::Pending)
            .count()
    }

    pub const fn submitted(&self) -> u64 {
        self.submitted
    }

    pub const fn completed(&self) -> u64 {
        self.completed
    }

    pub const fn timed_out(&self) -> u64 {
        self.timed_out
    }
}

impl Default for FencePool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: ContextId = Handle(1);
    const OTHER: ContextId = Handle(2);

    struct Mock {
        valid_buffer: BufferId,
        valid_pipeline: PipelineId,
        valid_surface: SurfaceId,
    }

    impl ResourceValidator for Mock {
        fn validate_buffer(
            &mut self,
            owner: ContextId,
            id: BufferId,
            offset: u64,
            length: u64,
            write: bool,
        ) -> Result<(), StatusCode> {
            if owner != OWNER {
                return Err(StatusCode::PermissionDenied);
            }
            if id != self.valid_buffer {
                return Err(StatusCode::InvalidHandle);
            }
            if offset.checked_add(length).is_none_or(|e| e > 4096) {
                return Err(StatusCode::OutOfRange);
            }
            if write {
                // The mock buffer is a render target.
            }
            Ok(())
        }

        fn validate_pipeline(
            &mut self,
            owner: ContextId,
            id: PipelineId,
        ) -> Result<(), StatusCode> {
            if owner != OWNER {
                return Err(StatusCode::PermissionDenied);
            }
            if id != self.valid_pipeline {
                return Err(StatusCode::InvalidHandle);
            }
            Ok(())
        }

        fn validate_surface(&mut self, owner: ContextId, id: SurfaceId) -> Result<(), StatusCode> {
            if owner != OWNER {
                return Err(StatusCode::PermissionDenied);
            }
            if id != self.valid_surface {
                return Err(StatusCode::InvalidHandle);
            }
            Ok(())
        }
    }

    fn mock() -> Mock {
        Mock {
            valid_buffer: Handle(10),
            valid_pipeline: Handle(20),
            valid_surface: Handle(30),
        }
    }

    #[test]
    fn valid_batch_is_summarized() {
        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::set_pipeline(Handle(20))).unwrap();
        cb.push(OWNER, Command::draw(Handle(10), 0, 3, 1, Handle(30)))
            .unwrap();
        cb.push(OWNER, Command::present(Handle(30), 0, 0)).unwrap();
        let summary = cb.validate(OWNER, &mut mock()).unwrap();
        assert_eq!(summary.commands, 3);
        assert_eq!(summary.draws, 1);
        assert_eq!(summary.presents, 1);
        assert_ne!(summary.checksum, 0);
        assert_eq!(cb.state(), BufferState::Validated);
    }

    #[test]
    fn owner_cannot_append_or_validate() {
        let mut cb = CommandBuffer::new(OWNER);
        assert_eq!(
            cb.push(OTHER, Command::signal()),
            Err(StatusCode::PermissionDenied)
        );
        cb.push(OWNER, Command::signal()).unwrap();
        assert_eq!(
            cb.validate(OTHER, &mut mock()),
            Err(StatusCode::PermissionDenied)
        );
    }

    #[test]
    fn invalid_resources_stop_validation() {
        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::draw(Handle(999), 0, 3, 1, Handle(30)))
            .unwrap();
        assert_eq!(
            cb.validate(OWNER, &mut mock()),
            Err(StatusCode::InvalidHandle)
        );
        assert_eq!(cb.state(), BufferState::Building);
    }

    #[test]
    fn overflowing_draw_range_is_rejected() {
        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::draw(Handle(10), u64::MAX, 3, 1, Handle(30)))
            .unwrap();
        assert_eq!(cb.validate(OWNER, &mut mock()), Err(StatusCode::OutOfRange));
    }

    #[test]
    fn zero_work_is_rejected() {
        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::draw(Handle(10), 0, 0, 1, Handle(30)))
            .unwrap();
        assert_eq!(
            cb.validate(OWNER, &mut mock()),
            Err(StatusCode::InvalidArgument)
        );
    }

    #[test]
    fn draw_needs_a_bound_pipeline_and_a_consistent_length() {
        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::draw(Handle(10), 0, 3, 1, Handle(30)))
            .unwrap();
        assert_eq!(
            cb.validate(OWNER, &mut mock()),
            Err(StatusCode::InvalidState)
        );

        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::set_pipeline(Handle(20))).unwrap();
        let mut short = Command::draw(Handle(10), 0, 3, 1, Handle(30));
        short.length = 1;
        cb.push(OWNER, short).unwrap();
        assert_eq!(
            cb.validate(OWNER, &mut mock()),
            Err(StatusCode::InvalidArgument)
        );

        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::set_pipeline(Handle(20))).unwrap();
        cb.push(OWNER, Command::draw(Handle(10), 0, 3, u32::MAX, Handle(30)))
            .unwrap();
        assert_eq!(cb.validate(OWNER, &mut mock()), Err(StatusCode::OutOfRange));
    }

    #[test]
    fn command_buffer_state_machine_is_strict() {
        let mut cb = CommandBuffer::new(OWNER);
        cb.push(OWNER, Command::signal()).unwrap();
        assert_eq!(cb.mark_submitted(OWNER), Err(StatusCode::InvalidState));
        cb.validate(OWNER, &mut mock()).unwrap();
        cb.mark_submitted(OWNER).unwrap();
        cb.mark_completed(OWNER).unwrap();
        assert_eq!(
            cb.push(OWNER, Command::signal()),
            Err(StatusCode::InvalidState)
        );
    }

    #[test]
    fn checksum_is_order_sensitive() {
        let a = [Command::signal(), Command::present(Handle(1), 0, 0)];
        let mut b = a;
        b.reverse();
        assert_ne!(checksum(&a), checksum(&b));
    }

    #[test]
    fn fences_enforce_owner_and_timeout() {
        let mut pool = FencePool::new();
        let id = pool.submit(OWNER, 100, 10).unwrap();
        assert_eq!(pool.poll(OTHER, id, 101), Err(StatusCode::PermissionDenied));
        assert_eq!(pool.poll(OWNER, id, 105), Ok(FenceState::Pending));
        assert_eq!(pool.poll(OWNER, id, 111), Ok(FenceState::TimedOut));
        assert_eq!(pool.complete(OWNER, id, 112), Err(StatusCode::InvalidState));
        pool.release(OWNER, id).unwrap();
        assert_eq!(pool.timed_out(), 1);
        assert_eq!(pool.pending(), 0);
    }

    #[test]
    fn fence_completion_is_ordered_and_counted() {
        let mut pool = FencePool::new();
        let a = pool.submit(OWNER, 1, 100).unwrap();
        let b = pool.submit(OWNER, 2, 100).unwrap();
        assert_eq!(pool.complete(OWNER, b, 3), Ok(()));
        assert_eq!(pool.complete(OWNER, a, 4), Ok(()));
        assert_eq!(pool.poll(OWNER, a, 5), Ok(FenceState::Completed));
        assert_eq!(pool.completed(), 2);
        assert_eq!(pool.submitted(), 2);
    }

    #[test]
    fn pending_fence_cannot_be_released() {
        let mut pool = FencePool::new();
        let id = pool.submit(OWNER, 1, 10).unwrap();
        assert_eq!(pool.release(OWNER, id), Err(StatusCode::Busy));
        pool.complete(OWNER, id, 2).unwrap();
        pool.release(OWNER, id).unwrap();
    }

    #[test]
    fn releasing_an_owner_reclaims_its_fences() {
        let mut pool = FencePool::new();
        let a = pool.submit(OWNER, 1, 10).unwrap();
        pool.complete(OWNER, a, 2).unwrap();
        let b = pool.submit(OWNER, 3, 10).unwrap();
        let other = pool.submit(OTHER, 3, 10).unwrap();
        // A pending fence is reclaimed too: the caller checked there is no
        // submission left that could complete it.
        assert_eq!(pool.release_owner(OWNER), 2);
        assert_eq!(pool.get(OWNER, a), Err(StatusCode::InvalidHandle));
        assert_eq!(pool.get(OWNER, b), Err(StatusCode::InvalidHandle));
        assert_eq!(
            pool.get(OTHER, other),
            Ok(Fence {
                id: other,
                owner: OTHER,
                sequence: 3,
                state: FenceState::Pending,
                submitted_tick: 3,
                timeout_ticks: 10,
                completed_tick: 0,
            })
        );
    }
}
