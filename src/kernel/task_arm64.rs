//! AegisARM64 task table for the shared kernel (`crate::kernel::task`).
//!
//! The full x86 scheduler in `task.rs` carries the syscall/ring-3 machinery;
//! ARM64 runs on [`crate::arch::aarch64::sched`] instead.  This module keeps
//! the task-table surface that shared filesystem and driver code reads, and
//! reports unsupported operations honestly instead of pretending.

use crate::sync::Spinlock;

pub const MAX_TASKS: usize = 32;
pub const MAX_CPUS: usize = 8;
pub const TASK_STACK_PAGES: usize = 4;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum TaskState {
    Unused,
    Ready,
    Running,
    Sleeping,
    Blocked,
    Stopped,
    Terminated,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum TaskPriority {
    Idle = 0,
    Low = 1,
    Normal = 2,
    High = 3,
}

/// Native executable metadata carried from launch verification.
#[derive(Copy, Clone)]
pub struct NativeContext {
    pub capabilities: u32,
    pub app_id: u32,
}

#[derive(Copy, Clone)]
pub struct Task {
    pub id: u32,
    pub name: [u8; 16],
    pub state: TaskState,
    pub uid: u16,
    pub last_cpu: u32,
    pub is_zombie: bool,
    pub home: [u8; 64],
    pub home_len: usize,
}

impl Task {
    pub const fn empty() -> Self {
        Self {
            id: 0,
            name: [0; 16],
            state: TaskState::Unused,
            uid: 0,
            last_cpu: 0,
            is_zombie: false,
            home: [0; 64],
            home_len: 0,
        }
    }
}

pub struct SchedState {
    pub tasks: [Task; MAX_TASKS],
    pub current: [Option<usize>; MAX_CPUS],
    next_id: u32,
}

impl SchedState {
    const fn new() -> Self {
        Self {
            tasks: [Task::empty(); MAX_TASKS],
            current: [None; MAX_CPUS],
            next_id: 1,
        }
    }
}

pub static SCHED: Spinlock<SchedState> = Spinlock::new(SchedState::new());

/// Register the boot context as task 0 on the current CPU.
pub fn init() {
    let cpu = crate::kernel::smp::get_current_cpu().min(MAX_CPUS - 1);
    let mut sched = SCHED.lock();
    let mut boot = Task::empty();
    boot.state = TaskState::Running;
    boot.id = 0;
    boot.name[..6].copy_from_slice(b"kernel");
    boot.home[0] = b'/';
    boot.home_len = 1;
    sched.tasks[0] = boot;
    sched.current[cpu] = Some(0);
}

fn current_index() -> Option<usize> {
    let cpu = crate::kernel::smp::get_current_cpu().min(MAX_CPUS - 1);
    SCHED.lock().current[cpu]
}

/// Working directory of the running task.
pub fn current_home() -> ([u8; 64], usize) {
    match current_index() {
        Some(index) => {
            let sched = SCHED.lock();
            (sched.tasks[index].home, sched.tasks[index].home_len)
        }
        None => ([0; 64], 0),
    }
}

pub fn active_task_count() -> usize {
    let sched = SCHED.lock();
    sched
        .tasks
        .iter()
        .filter(|task| task.state != TaskState::Unused)
        .count()
}

/// Register a kernel task with the ARM64 scheduler.
pub fn spawn(name: &str, entry: extern "C" fn() -> !) -> Option<u32> {
    crate::arch::aarch64::sched::spawn(entry)?;
    let mut sched = SCHED.lock();
    let id = sched.next_id;
    let index = sched.tasks.iter().position(|task| task.state == TaskState::Unused);
    if let Some(index) = index {
        sched.next_id = sched.next_id.wrapping_add(1);
        let mut task = Task::empty();
        task.id = id;
        task.state = TaskState::Ready;
        let bytes = name.as_bytes();
        let len = bytes.len().min(task.name.len());
        task.name[..len].copy_from_slice(&bytes[..len]);
        sched.tasks[index] = task;
        Some(id)
    } else {
        None
    }
}

pub fn yield_now() {
    crate::arch::aarch64::sched::yield_now();
}

/// The ARM64 tick source reschedules directly from the timer IRQ.
pub fn timer_tick() {}

/// No user tasks can be installed until the ARM64 EL0 path exists.
pub fn install_user_task_with_parent(
    _name: &str,
    _priority: TaskPriority,
    _pml4: *mut crate::mm::vmm::PageTable,
    _stack: usize,
    _point: (u64, u64),
    _context: Option<NativeContext>,
    _parent_pid: u32,
    _stdio: Option<[i32; 3]>,
    _something: Option<u32>,
) -> Option<u32> {
    crate::drivers::serial::println(
        "AegisARM64 task: user task installation is not implemented (EL0 path pending)",
    );
    None
}
