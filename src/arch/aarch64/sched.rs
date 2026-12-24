//! AegisSchedARM64 - native ARM64 task scheduler.
//!
//! Cooperative round-robin over a bounded set of kernel tasks, each with a
//! static stack and an ARM64 callee-saved context switch.  Preemption from the
//! generic-timer IRQ is the next step; this scheduler is the ARM64-native
//! counterpart of the x86 `AegisSchedx64` (`src/kernel/task.rs`).

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const SCHEDULER_NAME: &str = "AegisSchedARM64";

const MAX_TASKS: usize = 8;
const STACK_SIZE: usize = 16 * 1024;
/// Saved x19..x28, x29, x30 = six 16-byte pairs.
const FRAME_BYTES: usize = 96;

const FREE: u8 = 0;
const READY: u8 = 1;
const RUNNING: u8 = 2;

#[repr(align(16))]
struct TaskStack([u8; STACK_SIZE]);

// Stacks are handed out one per task slot and only touched by the scheduler.
unsafe impl Sync for TaskStack {}
static mut STACKS: [TaskStack; MAX_TASKS] = [const { TaskStack([0; STACK_SIZE]) }; MAX_TASKS];

#[derive(Copy, Clone)]
struct Task {
    sp: u64,
    elr: u64,
    spsr: u64,
    state: u8,
    id: u32,
}

impl Task {
    const EMPTY: Self = Self {
        sp: 0,
        elr: 0,
        spsr: 0,
        state: FREE,
        id: 0,
    };
}

struct Sched {
    tasks: [Task; MAX_TASKS],
    current: usize,
    next_id: u32,
    switches: u64,
    spawns: u64,
}

impl Sched {
    const fn new() -> Self {
        Self {
            tasks: [Task::EMPTY; MAX_TASKS],
            current: 0,
            next_id: 0,
            switches: 0,
            spawns: 0,
        }
    }
}

static SCHED: crate::sync::Spinlock<Sched> = crate::sync::Spinlock::new(Sched::new());
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static PREEMPT_TICKS: AtomicU64 = AtomicU64::new(0);

global_asm!(
    ".global arm64_switch_to",
    "arm64_switch_to:", // x0 = *mut u64 prev_sp, x1 = next sp
    "sub sp, sp, #96",
    "stp x19, x20, [sp, #16*0]",
    "stp x21, x22, [sp, #16*1]",
    "stp x23, x24, [sp, #16*2]",
    "stp x25, x26, [sp, #16*3]",
    "stp x27, x28, [sp, #16*4]",
    "stp x29, x30, [sp, #16*5]",
    "mov x2, sp",
    "str x2, [x0]",
    "mov sp, x1",
    "ldp x19, x20, [sp, #16*0]",
    "ldp x21, x22, [sp, #16*1]",
    "ldp x23, x24, [sp, #16*2]",
    "ldp x25, x26, [sp, #16*3]",
    "ldp x27, x28, [sp, #16*4]",
    "ldp x29, x30, [sp, #16*5]",
    "add sp, sp, #96",
    "ret",
    // Fresh tasks are entered from IRQ context with DAIF masked; unmask
    // before running the task body (x19 holds its entry address).
    ".global arm64_task_trampoline",
    "arm64_task_trampoline:",
    "msr daifclr, #2",
    "br x19",
);

unsafe extern "C" {
    fn arm64_switch_to(prev_sp: *mut u64, next_sp: u64);
    fn arm64_task_trampoline();
}

/// The boot context becomes task 0; spawned tasks are appended.
pub fn init() {
    let mut sched = SCHED.lock();
    sched.tasks = [Task::EMPTY; MAX_TASKS];
    sched.tasks[0] = Task {
        sp: 0,
        elr: 0,
        spsr: 0,
        state: RUNNING,
        id: 0,
    };
    sched.current = 0;
    sched.next_id = 1;
    INITIALIZED.store(true, Ordering::Release);
}

/// Register a task with its own stack.  The entry function must never return.
pub fn spawn(entry: extern "C" fn() -> !) -> Option<u32> {
    let mut sched = SCHED.lock();
    let index = sched.tasks.iter().position(|task| task.state == FREE)?;
    let id = sched.next_id;
    sched.next_id = sched.next_id.wrapping_add(1);
    let stack = unsafe { core::ptr::addr_of_mut!(STACKS[index].0).cast::<u8>() as usize };
    let top = (stack + STACK_SIZE) & !0xF;
    let frame = (top - FRAME_BYTES) as *mut u64;
    unsafe {
        for slot in 0..(FRAME_BYTES / 8) {
            frame.add(slot).write(0);
        }
        // x30 returns into the trampoline, which unmasks IRQs and branches
        // to the entry address held in x19.
        frame.add(0).write(entry as usize as u64);
        frame.add(11).write(arm64_task_trampoline as usize as u64);
    }
    sched.tasks[index] = Task {
        sp: (top - FRAME_BYTES) as u64,
        elr: entry as usize as u64,
        spsr: 0x5, // EL1h, interrupts enabled
        state: READY,
        id,
    };
    sched.spawns += 1;
    Some(id)
}

fn pick_next(sched: &mut Sched) -> usize {
    for step in 1..=MAX_TASKS {
        let index = (sched.current + step) % MAX_TASKS;
        if sched.tasks[index].state == READY {
            return index;
        }
    }
    sched.current
}

/// Give up the CPU to the next ready task (round robin).
pub fn yield_now() {
    if !crate::arch::aarch64::smp::is_boot_cpu() {
        return;
    }
    let flags = crate::arch::hal_irq::read_and_disable_interrupts();
    let mut elr: u64;
    let mut spsr: u64;
    unsafe {
        asm!("mrs {}, elr_el1", out(reg) elr, options(nostack, nomem));
        asm!("mrs {}, spsr_el1", out(reg) spsr, options(nostack, nomem));
    }
    let (prev_sp, next_sp) = {
        let mut sched = SCHED.lock();
        let prev = sched.current;
        let next = pick_next(&mut sched);
        if next == prev {
            crate::arch::hal_irq::restore_interrupts(flags);
            return;
        }
        sched.tasks[prev].elr = elr;
        sched.tasks[prev].spsr = spsr;
        sched.tasks[prev].state = READY;
        sched.tasks[next].state = RUNNING;
        sched.current = next;
        sched.switches += 1;
        // The pointer escapes the lock on purpose: interrupts are masked and
        // no other context can touch this slot until the switch completes.
        let prev_sp = &mut sched.tasks[prev].sp as *mut u64;
        (prev_sp, sched.tasks[next].sp)
    };
    unsafe { arm64_switch_to(prev_sp, next_sp) };
    // Runs in the resumed task.  A local captured before the switch belongs
    // to the previous task, so read the resumed task's saved return state
    // from the registry instead.
    let (resume_elr, resume_spsr) = {
        let sched = SCHED.lock();
        let current = sched.current;
        (sched.tasks[current].elr, sched.tasks[current].spsr)
    };
    unsafe {
        asm!("msr elr_el1, {}", in(reg) resume_elr, options(nostack, nomem));
        asm!("msr spsr_el1, {}", in(reg) resume_spsr, options(nostack, nomem));
    }
    crate::arch::hal_irq::restore_interrupts(flags);
}

/// Timer-driven preemption: switch every 10 ticks when another task is ready.
pub fn preempt() {
    if !INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    // Global scheduler state is boot-CPU only until per-CPU runqueues exist.
    if !crate::arch::aarch64::smp::is_boot_cpu() {
        return;
    }
    let tick = PREEMPT_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    if tick % 10 != 0 {
        return;
    }
    let has_ready = {
        let sched = SCHED.lock();
        sched.tasks.iter().any(|task| task.state == READY)
    };
    if has_ready {
        yield_now();
    }
}

/// Start the first ready task.  The boot context retires: from then on the
/// timer IRQ preempts between tasks, so every switch keeps ELR/SPSR valid.
pub fn run() -> ! {
    let next_sp = {
        let mut sched = SCHED.lock();
        let next = pick_next(&mut sched);
        if next == sched.current {
            crate::arch::aarch64::halt_wait();
            unreachable!();
        }
        let current = sched.current;
        sched.tasks[current].state = FREE; // boot context retires
        sched.tasks[next].state = RUNNING;
        sched.current = next;
        sched.switches += 1;
        sched.tasks[next].sp
    };
    let mut boot_sp = 0u64;
    unsafe { arm64_switch_to(&mut boot_sp, next_sp) };
    loop {
        crate::arch::aarch64::halt_wait();
    }
}
