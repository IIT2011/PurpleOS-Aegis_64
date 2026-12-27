//! Sandboxed In-Kernel Bytecode VM (`eBPF`-style Verifier + Interpreter)
//!
//! Safely executes verified, loop-free bytecode programs for live packet filtering,
//! telemetry hooks, and diagnostics without risking kernel panics or memory corruption.

use crate::sync::Spinlock;

pub const MAX_EBPF_INSNS: usize = 256;
pub const MAX_EBPF_PROGS: usize = 8;
pub const EBPF_STACK_BYTES: usize = 256;

// Opcodes
pub const BPF_MOV_IMM: u8 = 0x01;
pub const BPF_MOV_REG: u8 = 0x02;
pub const BPF_ADD_IMM: u8 = 0x03;
pub const BPF_ADD_REG: u8 = 0x04;
pub const BPF_SUB_IMM: u8 = 0x05;
pub const BPF_SUB_REG: u8 = 0x06;
pub const BPF_AND_IMM: u8 = 0x07;
pub const BPF_OR_IMM: u8 = 0x08;
pub const BPF_XOR_IMM: u8 = 0x09;
pub const BPF_LSH_IMM: u8 = 0x0A;
pub const BPF_RSH_IMM: u8 = 0x0B;
pub const BPF_LD_CTX_U32: u8 = 0x10; // dst = ctx[imm] (bounds-checked)
pub const BPF_JEQ_IMM: u8 = 0x20;    // if r[dst] == imm { pc += off }
pub const BPF_JGT_IMM: u8 = 0x21;    // if r[dst] > imm { pc += off }
pub const BPF_JMP: u8 = 0x22;        // pc += off (forward only)
pub const BPF_EXIT: u8 = 0x95;       // return r0

#[repr(C)]
#[derive(Copy, Clone)]
pub struct BpfInsn {
    pub op: u8,
    pub dst: u8,
    pub src: u8,
    pub off: i16,
    pub imm: i32,
}

impl BpfInsn {
    pub const EMPTY: Self = Self {
        op: 0,
        dst: 0,
        src: 0,
        off: 0,
        imm: 0,
    };
}

#[repr(u8)]
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum BpfAttachHook {
    None = 0,
    NetFilter = 1,
    SyscallTrace = 2,
    SchedTick = 3,
}

#[derive(Copy, Clone)]
pub struct BpfProgram {
    pub active: bool,
    pub owner: u32,
    pub hook: BpfAttachHook,
    pub insns: [BpfInsn; MAX_EBPF_INSNS],
    pub len: usize,
    pub executions: u64,
}

impl BpfProgram {
    const EMPTY: Self = Self {
        active: false,
        owner: 0,
        hook: BpfAttachHook::None,
        insns: [BpfInsn::EMPTY; MAX_EBPF_INSNS],
        len: 0,
        executions: 0,
    };
}

static BPF_PROGS: Spinlock<[BpfProgram; MAX_EBPF_PROGS]> =
    Spinlock::new([BpfProgram::EMPTY; MAX_EBPF_PROGS]);

/// Static verifier: guarantees acyclic forward-only control flow, valid registers (<11),
/// bounded context offsets, and guaranteed `BPF_EXIT` termination.
pub fn verify(insns: &[BpfInsn]) -> Result<(), &'static str> {
    if insns.is_empty() || insns.len() > MAX_EBPF_INSNS {
        return Err("eBPF program length out of bounds");
    }
    if insns.last().map(|i| i.op) != Some(BPF_EXIT) {
        return Err("eBPF program must terminate with BPF_EXIT");
    }
    for (pc, insn) in insns.iter().enumerate() {
        if insn.dst >= 11 || insn.src >= 11 {
            return Err("Invalid eBPF register index");
        }
        // r1 holds the kernel context pointer and r10 the kernel stack
        // pointer. Neither may be written, nor copied into another
        // register: otherwise `mov r0, r1; exit` would leak a kernel
        // address to the unprivileged caller. Jumps only read registers.
        let writes_register = !matches!(insn.op, BPF_JEQ_IMM | BPF_JGT_IMM | BPF_JMP | BPF_EXIT);
        if writes_register {
            if insn.dst == 1 || insn.dst == 10 {
                return Err("eBPF cannot write context or frame pointer registers");
            }
            if insn.src == 1 || insn.src == 10 {
                return Err("eBPF cannot copy context or frame pointer registers");
            }
        }
        match insn.op {
            BPF_MOV_IMM | BPF_MOV_REG | BPF_ADD_IMM | BPF_ADD_REG | BPF_SUB_IMM
            | BPF_SUB_REG | BPF_AND_IMM | BPF_OR_IMM | BPF_XOR_IMM | BPF_LSH_IMM
            | BPF_RSH_IMM | BPF_EXIT => {}
            BPF_LD_CTX_U32 => {
                if insn.imm < 0 || (insn.imm as usize) >= 16 {
                    return Err("eBPF context read out of bounds");
                }
            }
            BPF_JEQ_IMM | BPF_JGT_IMM | BPF_JMP => {
                if insn.off <= 0 {
                    return Err("Backward or zero-offset jump rejected (DAG required)");
                }
                let target = pc + 1 + (insn.off as usize);
                if target >= insns.len() {
                    return Err("eBPF jump target out of bounds");
                }
            }
            _ => return Err("Unknown eBPF opcode"),
        }
    }
    Ok(())
}

pub fn load_program(hook: BpfAttachHook, insns: &[BpfInsn]) -> Result<usize, &'static str> {
    verify(insns)?;
    let owner = crate::kernel::task::get_current_task_id();
    let mut progs = BPF_PROGS.lock();
    let idx = progs
        .iter()
        .position(|p| !p.active)
        .ok_or("eBPF program table full")?;
    progs[idx] = BpfProgram::EMPTY;
    progs[idx].active = true;
    progs[idx].owner = owner;
    progs[idx].hook = hook;
    progs[idx].len = insns.len();
    progs[idx].insns[..insns.len()].copy_from_slice(insns);
    Ok(idx)
}

/// The caller's task id and whether it is privileged (uid 0). Evaluated
/// before taking BPF_PROGS so no SCHED lock is ever nested inside it.
fn caller_identity() -> (u32, bool) {
    let current = crate::kernel::task::get_current_task_id();
    (
        current,
        crate::kernel::task::task_uid_by_id(current) == Some(0),
    )
}

fn caller_may_manage(owner: u32, current: u32, privileged: bool) -> bool {
    privileged || current == owner
}

pub fn unload_program(id: usize) -> Result<(), &'static str> {
    let (current, privileged) = caller_identity();
    let mut progs = BPF_PROGS.lock();
    if id >= MAX_EBPF_PROGS || !progs[id].active {
        return Err("Invalid eBPF program ID");
    }
    if !caller_may_manage(progs[id].owner, current, privileged) {
        return Err("eBPF program belongs to another task");
    }
    progs[id] = BpfProgram::EMPTY;
    Ok(())
}

/// The hook a program was loaded for. Callers that provide a hook context
/// must check it before executing (see `run_program_for_hook`).
pub fn program_hook(id: usize) -> Option<BpfAttachHook> {
    let progs = BPF_PROGS.lock();
    if id >= MAX_EBPF_PROGS || !progs[id].active {
        None
    } else {
        Some(progs[id].hook)
    }
}

/// Run only when the program is attached to the expected hook.
pub fn run_program_for_hook(
    id: usize,
    hook: BpfAttachHook,
    ctx: &[u32; 16],
) -> Result<u64, &'static str> {
    if program_hook(id) != Some(hook) {
        return Err("eBPF program is not attached to this hook");
    }
    run_program(id, ctx)
}

pub fn run_program(id: usize, ctx: &[u32; 16]) -> Result<u64, &'static str> {
    let (current, privileged) = caller_identity();
    let (insns, len) = {
        let mut progs = BPF_PROGS.lock();
        if id >= MAX_EBPF_PROGS || !progs[id].active {
            return Err("Invalid eBPF program ID");
        }
        if !caller_may_manage(progs[id].owner, current, privileged) {
            return Err("eBPF program belongs to another task");
        }
        progs[id].executions = progs[id].executions.saturating_add(1);
        (progs[id].insns, progs[id].len)
    };
    Ok(execute_verified(&insns[..len], ctx))
}

fn execute_verified(insns: &[BpfInsn], ctx: &[u32; 16]) -> u64 {
    let mut regs = [0u64; 11];
    let _stack = [0u8; EBPF_STACK_BYTES];
    regs[1] = ctx.as_ptr() as u64;
    regs[10] = _stack.as_ptr() as u64 + EBPF_STACK_BYTES as u64;

    let mut pc = 0usize;
    let mut steps = 0usize;
    while pc < insns.len() && steps < MAX_EBPF_INSNS {
        steps += 1;
        let insn = insns[pc];
        let d = insn.dst as usize;
        let s = insn.src as usize;
        match insn.op {
            BPF_MOV_IMM => regs[d] = insn.imm as i64 as u64,
            BPF_MOV_REG => regs[d] = regs[s],
            BPF_ADD_IMM => regs[d] = regs[d].wrapping_add(insn.imm as i64 as u64),
            BPF_ADD_REG => regs[d] = regs[d].wrapping_add(regs[s]),
            BPF_SUB_IMM => regs[d] = regs[d].wrapping_sub(insn.imm as i64 as u64),
            BPF_SUB_REG => regs[d] = regs[d].wrapping_sub(regs[s]),
            BPF_AND_IMM => regs[d] &= insn.imm as u32 as u64,
            BPF_OR_IMM => regs[d] |= insn.imm as u32 as u64,
            BPF_XOR_IMM => regs[d] ^= insn.imm as u32 as u64,
            BPF_LSH_IMM => regs[d] = regs[d].wrapping_shl((insn.imm as u32) & 63),
            BPF_RSH_IMM => regs[d] = regs[d].wrapping_shr((insn.imm as u32) & 63),
            BPF_LD_CTX_U32 => {
                let idx = (insn.imm as usize).min(15);
                regs[d] = u64::from(ctx[idx]);
            }
            BPF_JEQ_IMM => {
                if regs[d] == (insn.imm as i64 as u64) {
                    pc += 1 + (insn.off as usize);
                    continue;
                }
            }
            BPF_JGT_IMM => {
                if regs[d] > (insn.imm as i64 as u64) {
                    pc += 1 + (insn.off as usize);
                    continue;
                }
            }
            BPF_JMP => {
                pc += 1 + (insn.off as usize);
                continue;
            }
            BPF_EXIT => {
                // Defense in depth: never hand a kernel pointer back to the
                // caller, even if a verifier rule were ever bypassed.
                let value = regs[0];
                let stack_floor = regs[10].saturating_sub(EBPF_STACK_BYTES as u64);
                if value == regs[1] || (value >= stack_floor && value <= regs[10]) {
                    return 0;
                }
                return value;
            }
            _ => return 0,
        }
        pc += 1;
    }
    regs[0]
}

// ---- Shared Kernel eBPF Maps & Hook Attach Points ----

pub const MAX_BPF_MAPS: usize = 8;
pub const BPF_MAP_ENTRIES: usize = 64;
pub const EBPF_HOOK_NONE: u8 = 0;
pub const EBPF_HOOK_SYSCALL: u8 = 1;
pub const EBPF_HOOK_NET_INGRESS: u8 = 2;

#[derive(Copy, Clone)]
pub struct BpfMap {
    pub active: bool,
    pub keys: [u64; BPF_MAP_ENTRIES],
    pub vals: [u64; BPF_MAP_ENTRIES],
    pub used: [bool; BPF_MAP_ENTRIES],
}

impl BpfMap {
    const EMPTY: Self = Self {
        active: false,
        keys: [0; BPF_MAP_ENTRIES],
        vals: [0; BPF_MAP_ENTRIES],
        used: [false; BPF_MAP_ENTRIES],
    };
}

static BPF_MAPS: crate::sync::Spinlock<[BpfMap; MAX_BPF_MAPS]> =
    crate::sync::Spinlock::new([BpfMap::EMPTY; MAX_BPF_MAPS]);

pub fn map_create() -> Result<usize, &'static str> {
    let mut maps = BPF_MAPS.lock();
    let idx = maps.iter().position(|m| !m.active).ok_or("eBPF map table full")?;
    maps[idx] = BpfMap::EMPTY;
    maps[idx].active = true;
    Ok(idx)
}

pub fn map_update(map_id: usize, key: u64, val: u64) -> Result<(), &'static str> {
    let mut maps = BPF_MAPS.lock();
    if map_id >= MAX_BPF_MAPS || !maps[map_id].active {
        return Err("Invalid eBPF map ID");
    }
    let m = &mut maps[map_id];
    if let Some(i) = (0..BPF_MAP_ENTRIES).find(|&i| m.used[i] && m.keys[i] == key) {
        m.vals[i] = val;
        return Ok(());
    }
    let slot = (0..BPF_MAP_ENTRIES)
        .find(|&i| !m.used[i])
        .ok_or("eBPF map full")?;
    m.used[slot] = true;
    m.keys[slot] = key;
    m.vals[slot] = val;
    Ok(())
}

pub fn map_lookup(map_id: usize, key: u64) -> Option<u64> {
    let maps = BPF_MAPS.lock();
    if map_id >= MAX_BPF_MAPS || !maps[map_id].active {
        return None;
    }
    let m = &maps[map_id];
    (0..BPF_MAP_ENTRIES)
        .find(|&i| m.used[i] && m.keys[i] == key)
        .map(|i| m.vals[i])
}
