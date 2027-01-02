use crate::arch::x86_64::cpu::{hlt, sti};
use crate::mm::pmm::{alloc_frames, free_frames, PAGE_SIZE};
/// Name of the x86_64 scheduler implementation.
pub const SCHEDULER_NAME: &str = "AegisSchedx64";

use crate::sync::Spinlock;

pub const MAX_TASKS: usize = 32;

/// U-02 per-user task quota: one uid may hold at most this many live
/// tasks (threads + processes), so a fork/thread bomb cannot take
/// every slot from other users or kernel spawns. Root (uid 0) and
/// kernel tasks are exempt.
pub const MAX_TASKS_PER_UID: usize = 16;

/// U-02 per-user charged user-memory quota (mmap + brk + native heap
/// + fork copies, summed over the uid's live tasks).
pub const PER_UID_MEM_LIMIT: u64 = 2048 * 1024 * 1024;

fn uid_live_count_locked(s: &SchedState, uid: u16) -> usize {
    if uid == 0 {
        return 0;
    }
    s.tasks
        .iter()
        .filter(|t| {
            t.uid == uid
                && !matches!(t.state, TaskState::Unused | TaskState::Terminated)
        })
        .count()
}

fn uid_mem_used_locked(s: &SchedState, uid: u16) -> u64 {
    if uid == 0 {
        return 0;
    }
    s.tasks
        .iter()
        .filter(|t| {
            t.uid == uid
                && !matches!(t.state, TaskState::Unused | TaskState::Terminated)
        })
        .fold(0u64, |acc, t| acc.saturating_add(t.user_mem_bytes))
}

/// True when the calling task has a pending deferred kill.
pub fn current_force_exit() -> bool {
    let cpu_id = get_current_cpu();
    let s = SCHED.lock();
    s.current[cpu_id]
        .map(|idx| s.tasks[idx].force_exit)
        .unwrap_or(false)
}
pub const MAX_CPUS: usize = 32;
// Native GUI tasks can enter the filesystem and shell from a syscall on
// their kernel stack, including while other application stacks are live.
// 64 pages (256 KiB): filesystem call chains (e.g. compressed write:
// test/shell -> splice -> store -> truncate-physical -> transactional
// write -> journal commit) legitimately nest many multi-KiB frames in
// debug builds; 16/32 pages overflowed in AegisFS fault tests (measured
// RSP crossing boot_stack_bottom). Matches the 256 KiB boot stack.
pub(crate) const TASK_STACK_PAGES: usize = 64;
const TASK_STACK_SIZE: usize = TASK_STACK_PAGES * PAGE_SIZE;

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum TaskState {
    Unused,
    Ready,
    Running,
    Sleeping,
    Blocked,
    Stopped,
    Terminated,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum TaskPriority {
    Idle = 0,
    Low = 1,
    Normal = 2,
    High = 3,
}

impl TaskPriority {
    pub fn from_u32(val: u32) -> Self {
        match val {
            0 => TaskPriority::Idle,
            1 => TaskPriority::Low,
            2 => TaskPriority::Normal,
            _ => TaskPriority::High,
        }
    }
    pub fn as_u32(&self) -> u32 {
        *self as u32
    }
}

#[repr(C, align(16))]
struct SimdState([u8; 512]);

impl SimdState {
    const fn initial() -> Self {
        let mut bytes = [0; 512];
        bytes[0] = 0x7f;
        bytes[1] = 0x03;
        bytes[24] = 0x80;
        bytes[25] = 0x1f;
        Self(bytes)
    }
}

#[derive(Clone, Copy)]
pub struct NativeContext {
    pub capabilities: u32,
    pub app_id: crate::kernel::app_runtime::AppId,
    /// Placement scope proven at verified launch (U-01): privileged
    /// dispatch arms and the SYSADMIN manifest bit require System.
    /// Derived from where the bundle was resolved, never from the
    /// bundle's own claims.
    pub scope: crate::kernel::apapplication::Scope,
}

#[derive(Clone, Copy)]
pub struct NativeTaskInfo {
    pub id: u32,
    pub app_id: Option<crate::kernel::app_runtime::AppId>,
    pub state: TaskState,
}

impl NativeTaskInfo {
    pub const EMPTY: Self = Self {
        id: 0,
        app_id: None,
        state: TaskState::Unused,
    };
}

pub(crate) const NATIVE_MAPPINGS: usize = 512;

pub struct Task {
    pub id: u32,
    pub name: [u8; 16],
    pub rsp: u64,
    pub stack_base: u64,
    pub stack_pages: usize,
    pub state: TaskState,
    pub priority: TaskPriority,
    pub time_slice_ticks: u32,
    pub ticks_remaining: u32,
    pub sleep_until_ticks: u64,
    pub ready_since_tick: u64,
    pub cpu_affinity: u64,
    pub last_cpu: u32,
    pub is_user: bool,
    pub(crate) uid: u16,
    pub(crate) gid: u16,
    pub cr3: u64,
    pub owns_cr3: bool,
    pub kpti: crate::mm::vmm::KptiAddressSpace,
    pub fs_base: u64,
    pub clear_child_tid: u64,
    // POSIX Process Control Block
    pub ppid: u32,
    pub pgid: u32,
    pub sid: u32,
    pub exit_code: i32,
    pub is_zombie: bool,
    pub fd_table: [crate::kernel::posix::FileDescriptor; crate::kernel::posix::MAX_FD_PER_TASK],
    pub vmas: [crate::kernel::posix::Vma; crate::kernel::posix::MAX_VMAS_PER_TASK],
    pub cwd: [u8; 64],
    pub cwd_len: usize,
    /// Home directory of the task's user identity (set at spawn / account
    /// assignment; independent of cwd so chdir cannot change identity).
    pub home: [u8; 64],
    pub home_len: usize,
    pub umask: u32,
    pub brk_start: u64,
    pub brk_current: u64,
    pub sig_pending: u64,
    pub sig_mask: u64,
    pub sig_handlers: [u64; 64],
    pub sig_restorers: [u64; 64],
    pub sig_action_masks: [u64; 64],
    pub sig_action_flags: [u64; 64],
    pub cap_mask: u64,
    pub cgroup_id: u16,
    pub cpu_ticks: u64,
    pub syscall_count: u64,
    /// Deferred kill: set by kill_native/kill for native tasks. The task
    /// exits via exit_with_code at the next syscall boundary instead of
    /// being terminated in place (which could strand kernel locks held
    /// mid-syscall, e.g. the compositor lock during present()).
    pub force_exit: bool,
    /// True while this task is inside syscall_dispatch (set/cleared by
    /// the dispatch wrapper). schedule() must not switch away from a
    /// force_exit task in this state until it reaches the boundary.
    pub in_syscall: bool,
    pub native: Option<NativeContext>,
    pub(crate) native_heap: alloc::vec::Vec<(u64, u64)>,
    /// U-02: user-mapping bytes charged to this task (mmap/brk/native
    /// heap/fork copy). Per-uid quota sums this over the uid's live
    /// tasks. Threads sharing a CR3 charge 0 (charged once to the
    /// space owner); terminated tasks stop counting at exit.
    pub user_mem_bytes: u64,
    simd: SimdState,
}

const fn default_fd_table(
) -> [crate::kernel::posix::FileDescriptor; crate::kernel::posix::MAX_FD_PER_TASK] {
    crate::kernel::posix::default_fd_table()
}

impl Task {
    pub const fn empty() -> Self {
        Self {
            id: 0,
            name: [0; 16],
            rsp: 0,
            stack_base: 0,
            stack_pages: 0,
            state: TaskState::Unused,
            priority: TaskPriority::Normal,
            time_slice_ticks: 10,
            ticks_remaining: 10,
            sleep_until_ticks: 0,
            ready_since_tick: 0,
            cpu_affinity: !0,
            last_cpu: 0,
            is_user: false,
            uid: 0,
            gid: 0,
            cr3: 0,
            owns_cr3: false,
            kpti: crate::mm::vmm::KptiAddressSpace { kernel_cr3: 0, user_cr3: 0, pcid: 0 },
            fs_base: 0,
            clear_child_tid: 0,
            ppid: 0,
            pgid: 1,
            sid: 1,
            exit_code: 0,
            is_zombie: false,
            fd_table: default_fd_table(),
            vmas: [crate::kernel::posix::Vma::empty(); crate::kernel::posix::MAX_VMAS_PER_TASK],
            cwd: [
                b'/', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
            cwd_len: 1,
            home: [0; 64],
            home_len: 0,
            umask: 0o022,
            brk_start: 0x0000_0000_1000_0000,
            brk_current: 0x0000_0000_1000_0000,
            sig_pending: 0,
            sig_mask: 0,
            sig_handlers: [0; 64],
            sig_restorers: [0; 64],
            sig_action_masks: [0; 64],
            sig_action_flags: [0; 64],
            cap_mask: 0,
            cgroup_id: 0,
            cpu_ticks: 0,
            syscall_count: 0,
            force_exit: false,
            in_syscall: false,
            native: None,
            native_heap: alloc::vec::Vec::new(),
            user_mem_bytes: 0,
            simd: SimdState::initial(),
        }
    }
}

pub struct SchedState {
    pub tasks: [Task; MAX_TASKS],
    pub current: [Option<usize>; MAX_CPUS],
    pub next_id: u32,
    pub ticks: u64,
}

pub static SCHED: Spinlock<SchedState> = Spinlock::new(SchedState {
    tasks: [
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
        Task::empty(),
    ],
    current: [None; MAX_CPUS],
    next_id: 1,
    ticks: 0,
});

extern "C" {
    fn switch_context(
        old_rsp: *mut u64,
        new_rsp: u64,
        lock_to_release: *const core::sync::atomic::AtomicBool,
    );
    fn task_trampoline();
    fn user_task_trampoline();
    fn user_fork_trampoline();
    fn user_clone_trampoline();
    pub fn enter_user_mode(entry_rip: u64, user_rsp: u64) -> !;
}

pub fn task_trampoline_addr() -> u64 {
    task_trampoline as *const () as usize as u64
}

#[unsafe(no_mangle)]
pub extern "C" fn task_entry_wrapper(entry: extern "C" fn(*mut u8), arg: *mut u8) {
    sti();
    entry(arg);
    exit();
}

pub fn init() {
    let mut s = SCHED.lock();
    s.next_id = 1;

    // Task 0 is kernel main on CPU 0
    let main_idx = 0;
    let tid = s.next_id;
    s.next_id += 1;
    let t = &mut s.tasks[main_idx];
    t.id = tid;
    let name = b"kernel_main\0";
    t.name[0..name.len()].copy_from_slice(name);
    t.state = TaskState::Running;
    t.priority = TaskPriority::Normal;
    t.time_slice_ticks = 10;
    t.ticks_remaining = 10;
    t.cpu_affinity = 1;
    t.last_cpu = 0;
    t.cap_mask = crate::kernel::purple_abi::PURPLE_CAP_ALL;
    s.current[0] = Some(main_idx);
    drop(s);

    // Spawn idle task (ID 2) with proper stack
    spawn("idle", idle_task, core::ptr::null_mut(), TaskPriority::Idle);
    crate::kernel::topology_sched::probe_current_cpu(0);

    crate::drivers::serial::println(
        "Scheduler: AegisSched_64 / PurpleSched Pure Rust Scheduler Initialized",
    );
}

extern "C" fn idle_task(_arg: *mut u8) {
    loop {
        hlt();
    }
}

pub fn init_ap(cpu_id: usize) {
    let mut s = SCHED.lock();
    // Idle task for this AP
    if let Some(idx) = alloc_task_slot(&mut s) {
        let tid = s.next_id;
        s.next_id += 1;
        let t = &mut s.tasks[idx];
        t.id = tid;
        let mut name = [0u8; 16];
        name[0] = b'i';
        name[1] = b'd';
        name[2] = b'l';
        name[3] = b'e';
        name[4] = b'-';
        name[5] = b'0' + (cpu_id as u8);
        t.name = name;
        t.state = TaskState::Running;
        t.priority = TaskPriority::Idle;
        t.cap_mask = crate::kernel::purple_abi::PURPLE_CAP_ALL;
        t.cpu_affinity = 1 << cpu_id;
        t.last_cpu = cpu_id as u32;
        s.current[cpu_id] = Some(idx);
    }
}

pub(crate) fn reclaim_task_at(s: &mut SchedState, idx: usize) {
    let tid = s.tasks[idx].id;
    let stack_base = s.tasks[idx].stack_base;
    let stack_pages = if s.tasks[idx].stack_pages > 0 {
        s.tasks[idx].stack_pages
    } else {
        TASK_STACK_PAGES
    };
    let kpti_to_free = s.tasks[idx].kpti;
    s.tasks[idx].kpti = crate::mm::vmm::KptiAddressSpace { kernel_cr3: 0, user_cr3: 0, pcid: 0 };
    let cr3 = s.tasks[idx].cr3;
    let fd_indices = crate::kernel::posix::take_fd_indices(&mut s.tasks[idx].fd_table);
    s.tasks[idx].stack_base = 0;
    s.tasks[idx].stack_pages = 0;
    s.tasks[idx].cr3 = 0;
    s.tasks[idx].owns_cr3 = false;
    s.tasks[idx].fs_base = 0;
    s.tasks[idx].clear_child_tid = 0;
    if tid != 0 {
        crate::kernel::events::unsubscribe(tid);
        crate::kernel::purple_abi::release_fb_for_task(tid);
        // K-07: SCHED is held here, so channel/timer/SHM release is
        // queued and drained lock-free of SCHED by exit/epilogue paths.
        crate::kernel::purple_abi::queue_task_release(tid);
    }
    crate::kernel::containers::unregister_task(s.tasks[idx].cgroup_id);
    #[cfg(target_arch = "x86_64")]
    crate::kernel::drm_ipc::release_master(s.tasks[idx].id);
    crate::kernel::isolation::teardown_process_boundary(s.tasks[idx].id);
    crate::kernel::posix::release_fd_indices(&fd_indices);
    if stack_base != 0 {
        let _ = free_frames(stack_base as usize, stack_pages);
    }
    if cr3 != 0 {
        let still_shared = s.tasks.iter().enumerate().any(|(j, other)| {
            j != idx && !matches!(other.state, TaskState::Unused) && other.cr3 == cr3
        });
        if !still_shared {
            crate::mm::vmm::destroy_kpti_user_pml4(&kpti_to_free);
        crate::mm::vmm::destroy_pml4(cr3 as *mut crate::mm::vmm::PageTable);
        }
    }
}

pub fn record_current_syscall() {
    let cpu_id = get_current_cpu();
    if let Some(mut s) = SCHED.try_lock() {
        if let Some(cur_idx) = s.current[cpu_id] {
            s.tasks[cur_idx].syscall_count = s.tasks[cur_idx].syscall_count.saturating_add(1);
        }
    }
}

pub(crate) fn alloc_task_slot(s: &mut SchedState) -> Option<usize> {
    for i in 0..MAX_TASKS {
        if s.tasks[i].state == TaskState::Unused {
            return Some(i);
        } else if s.tasks[i].state == TaskState::Terminated {
            // A task killed from another CPU can remain on its old stack until
            // that CPU switches away. Never reclaim resources while it's current.
            if s.current.iter().any(|current| *current == Some(i)) {
                continue;
            }
            // Keep wait4 zombies: a terminated task whose parent (reaper) is
            // still alive must not be reclaimed here, or wait4 would lose the
            // exit status and return ECHILD. Orphans (ppid gone) are fair game.
            let ppid = s.tasks[i].ppid;
            if ppid != 0
                && s.tasks.iter().any(|parent| {
                    parent.id == ppid
                        && !matches!(parent.state, TaskState::Unused | TaskState::Terminated)
                })
            {
                continue;
            }
            reclaim_task_at(s, i);
            // Fully reset the slot so stale fields (native context, heap,
            // fds, ppid) cannot leak into the next task, including AP idle
            // tasks that init_ap fills in directly.
            s.tasks[i] = Task::empty();
            return Some(i);
        }
    }
    None
}

pub fn spawn(
    name_str: &str,
    entry: extern "C" fn(*mut u8),
    arg: *mut u8,
    prio: TaskPriority,
) -> Option<u32> {
    spawn_affined(name_str, entry, arg, prio, !0)
}

pub fn spawn_affined(
    name_str: &str,
    entry: extern "C" fn(*mut u8),
    arg: *mut u8,
    prio: TaskPriority,
    affinity: u64,
) -> Option<u32> {
    let stack_phys = alloc_frames(TASK_STACK_PAGES)?;
    let stack_top = stack_phys + TASK_STACK_SIZE;

    let mut s = SCHED.lock();
    let idx = match alloc_task_slot(&mut s) {
        Some(idx) => idx,
        None => {
            drop(s);
            let _ = free_frames(stack_phys, TASK_STACK_PAGES);
            return None;
        }
    };
    s.tasks[idx] = Task::empty();

    let tid = s.next_id;
    s.next_id += 1;

    let t = &mut s.tasks[idx];
    t.id = tid;
    let mut name = [0u8; 16];
    let b = name_str.as_bytes();
    let len = b.len().min(15);
    name[0..len].copy_from_slice(&b[0..len]);
    t.name = name;

    t.stack_base = stack_phys as u64;
    t.stack_pages = TASK_STACK_PAGES;
    t.state = TaskState::Ready;
    t.priority = prio;
    t.time_slice_ticks = match prio {
        TaskPriority::High => 20,
        TaskPriority::Normal => 10,
        TaskPriority::Low => 5,
        TaskPriority::Idle => 1,
    };
    t.ticks_remaining = t.time_slice_ticks;
    t.cpu_affinity = affinity;
    t.is_user = false;
    t.cap_mask = crate::kernel::purple_abi::PURPLE_CAP_ALL;

    // Setup initial kernel stack frame for switch_context:
    // [stack layout for task_trampoline]: entry function pointer, arg pointer
    // [rsp+0]: task_trampoline return address
    // [rsp+8..]: pushed callee-saved registers (r15, r14, r13, r12, rbp, rbx, rflags)
    unsafe {
        let mut sp = stack_top as *mut u64;

        // Arguments for task_trampoline
        sp = sp.sub(1);
        *sp = arg as u64;
        sp = sp.sub(1);
        *sp = entry as *const () as usize as u64;

        // Trampoline return address
        sp = sp.sub(1);
        *sp = task_trampoline as *const () as usize as u64;

        // Callee-saved registers popped by switch_context
        sp = sp.sub(1);
        *sp = 0x202; // RFLAGS with IF enabled
        sp = sp.sub(1);
        *sp = 0; // RBX
        sp = sp.sub(1);
        *sp = 0; // RBP
        sp = sp.sub(1);
        *sp = 0; // R12
        sp = sp.sub(1);
        *sp = 0; // R13
        sp = sp.sub(1);
        *sp = 0; // R14
        sp = sp.sub(1);
        *sp = 0; // R15

        t.rsp = sp as u64;
    }

    crate::kernel::smp::broadcast_resched();
    Some(tid)
}

pub const USER_CODE_BASE: u64 = 0x0040_0000;
pub const USER_STACK_TOP: u64 = 0x0000_7FFF_FFFF_0000;
pub const USER_STACK_PAGES: usize = 4; // 16 KiB user stack

/// Default cooperative Ring 3 worker binary:
/// .loop:
///   mov $24, %eax (SYS_SCHED_YIELD)
///   syscall
///   jmp .loop
pub static DEFAULT_USER_WORKER_CODE: [u8; 9] =
    [0xb8, 0x18, 0x00, 0x00, 0x00, 0x0f, 0x05, 0xeb, 0xf7];

pub fn aslr_page_offset(max_pages: u64) -> u64 {
    if max_pages <= 1 {
        return 0;
    }
    let mut bytes = [0u8; 8];
    crate::crypto::fill_random(&mut bytes);
    (u64::from_le_bytes(bytes) % max_pages) * 4096
}

/// Spawns a true Ring 3 user process with an isolated PML4 page table,
/// dedicated user code segment at canonical `USER_CODE_BASE`, and ASLR-randomized
/// user stack.
pub fn spawn_user_program(name_str: &str, code: &[u8], prio: TaskPriority) -> Option<u32> {
    spawn_user_program_impl(name_str, code, prio, None)
}

/// Spawns a user program under an explicit identity (uid/gid/home),
/// independent of the globally active profile. Used by the user/user
/// separation guest tests to create genuinely distinct users.
pub fn spawn_user_program_as(
    name_str: &str,
    code: &[u8],
    prio: TaskPriority,
    uid: u16,
    gid: u16,
    home: &str,
) -> Option<u32> {
    let mut home_buf = [0u8; 64];
    let home_len = home.len().min(63);
    home_buf[..home_len].copy_from_slice(&home.as_bytes()[..home_len]);
    spawn_user_program_impl(name_str, code, prio, Some((uid, gid, home_buf, home_len)))
}

fn spawn_user_program_impl(
    name_str: &str,
    code: &[u8],
    prio: TaskPriority,
    account_override: Option<(u16, u16, [u8; 64], usize)>,
) -> Option<u32> {
    if code.is_empty() {
        return None;
    }
    let stack_top = USER_STACK_TOP - aslr_page_offset(256);
    let code_len = u64::try_from(code.len()).ok()?;
    let user_stack_bottom = stack_top.checked_sub((USER_STACK_PAGES * 4096) as u64)?;
    let max_code_len = user_stack_bottom.checked_sub(USER_CODE_BASE)?;
    if code_len > max_code_len {
        return None;
    }
    let code_pages = code.len().checked_add(4095)?.checked_div(4096)?;

    let kernel_stack_phys = alloc_frames(TASK_STACK_PAGES)?;
    let pml4 = match crate::mm::vmm::create_pml4() {
        Some(pml4) => pml4,
        None => {
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return None;
        }
    };

    // Map user code pages
    for i in 0..code_pages {
        let code_frame = match alloc_frames(1) {
            Some(frame) => frame,
            None => {
                crate::mm::vmm::destroy_pml4(pml4);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                return None;
            }
        };
        let frame_ptr = code_frame as *mut u8;
        unsafe {
            frame_ptr.write_bytes(0, 4096);
            let offset = i * 4096;
            let chunk_len = (code.len() - offset).min(4096);
            core::ptr::copy_nonoverlapping(code[offset..].as_ptr(), frame_ptr, chunk_len);
        }
        let vaddr = USER_CODE_BASE + (i * 4096) as u64;
        if let Err(_) =
            crate::mm::vmm::map_page(
                pml4,
                vaddr,
                code_frame as u64,
                crate::mm::vmm::PAGE_USER | crate::mm::vmm::PAGE_SW_OWNED,
            )
        {
            let _ = free_frames(code_frame, 1);
            crate::mm::vmm::destroy_pml4(pml4);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return None;
        }
    }

    // Map user stack pages
    for i in 0..USER_STACK_PAGES {
        let stack_frame = match alloc_frames(1) {
            Some(frame) => frame,
            None => {
                crate::mm::vmm::destroy_pml4(pml4);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                return None;
            }
        };
        unsafe {
            (stack_frame as *mut u8).write_bytes(0, 4096);
        }
        let vaddr = stack_top - ((i + 1) * 4096) as u64;
        if let Err(_) = crate::mm::vmm::map_page(
            pml4,
            vaddr,
            stack_frame as u64,
            crate::mm::vmm::PAGE_USER
                | crate::mm::vmm::PAGE_WRITABLE
                | crate::mm::vmm::PAGE_NO_EXECUTE
                | crate::mm::vmm::PAGE_SW_OWNED,
        ) {
            let _ = free_frames(stack_frame, 1);
            crate::mm::vmm::destroy_pml4(pml4);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return None;
        }
    }

    install_user_task_with_parent(
        name_str,
        prio,
        pml4,
        kernel_stack_phys,
        (USER_CODE_BASE, stack_top - 16),
        None,
        0,
        None,
        account_override,
        0,
    )
}

#[allow(dead_code)]
pub(crate) fn install_user_task(
    name_str: &str,
    prio: TaskPriority,
    pml4: *mut crate::mm::vmm::PageTable,
    kernel_stack_phys: usize,
    point: (u64, u64),
    native: Option<NativeContext>,
) -> Option<u32> {
    install_user_task_with_parent(name_str, prio, pml4, kernel_stack_phys, point, native, 0, None, None, 0)
}

pub(crate) fn install_user_task_with_parent(
    name_str: &str,
    prio: TaskPriority,
    pml4: *mut crate::mm::vmm::PageTable,
    kernel_stack_phys: usize,
    (user_rip, user_rsp): (u64, u64),
    native: Option<NativeContext>,
    parent_pid: u32,
    stdio: Option<[i32; 3]>,
    account_override: Option<(u16, u16, [u8; 64], usize)>,
    initial_fs_base: u64,
) -> Option<u32> {
    let kernel_stack_top = kernel_stack_phys + TASK_STACK_SIZE;
    let mut s = SCHED.lock();
    // U-02: per-user task quota, checked against the identity this
    // task will carry (override > parent > active profile), before a
    // slot is consumed. Root/kernel spawns are exempt.
    let prospective_uid = match account_override {
        Some((u, _, _, _)) => u,
        None => s
            .tasks
            .iter()
            .find(|pt| {
                pt.id == parent_pid
                    && parent_pid != 0
                    && !matches!(pt.state, TaskState::Unused | TaskState::Terminated)
            })
            .map(|pt| pt.uid)
            .unwrap_or_else(|| crate::kernel::accounts::local().uid),
    };
    if prospective_uid != 0
        && uid_live_count_locked(&s, prospective_uid) >= MAX_TASKS_PER_UID
    {
        drop(s);
        crate::mm::vmm::destroy_pml4(pml4);
        let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
        return None;
    }
    let idx = match alloc_task_slot(&mut s) {
        Some(idx) => idx,
        None => {
            drop(s);
            crate::mm::vmm::destroy_pml4(pml4);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return None;
        }
    };
    s.tasks[idx] = Task::empty();

    let tid = s.next_id;
    let Some(next_id) = tid.checked_add(1) else {
        drop(s);
        crate::mm::vmm::destroy_pml4(pml4);
        let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
        return None;
    };
    s.next_id = next_id;

    let online = (crate::kernel::smp::get_online_count() as usize).clamp(1, MAX_CPUS);
    let mut loads = [0usize; crate::kernel::topology_sched::MAX_TOPO_CPUS];
    for task in s.tasks.iter() {
        if !matches!(task.state, TaskState::Unused | TaskState::Terminated)
            && task.priority != TaskPriority::Idle
        {
            let c = (task.last_cpu as usize).min(loads.len() - 1);
            loads[c] = loads[c].saturating_add(1);
        }
    }
    let best_cpu = crate::kernel::topology_sched::select_best_cpu(
        !0,
        if online > 1 { (tid as usize) % online } else { 0 },
        prio,
        online,
        &loads,
    );

    let parent_fds = if parent_pid != 0 {
        s.tasks
            .iter()
            .find(|pt| pt.id == parent_pid && !matches!(pt.state, TaskState::Unused | TaskState::Terminated))
            .map(|pt| pt.fd_table)
    } else {
        None
    };

    // Identity inheritance lookup (before the mutable borrow of the
    // new task below): parent's uid/gid/home if it still exists.
    let parent_identity = if parent_pid != 0 {
        s.tasks
            .iter()
            .find(|pt| {
                pt.id == parent_pid
                    && !matches!(pt.state, TaskState::Unused | TaskState::Terminated)
            })
            .map(|pt| (pt.uid, pt.gid, pt.home, pt.home_len))
    } else {
        None
    };

    let t = &mut s.tasks[idx];
    t.id = tid;
    t.ppid = parent_pid;
    let mut retained = [crate::kernel::posix::FileDescriptor::unused();
        crate::kernel::posix::MAX_FD_PER_TASK];
    let mut has_retained = false;
    if let (Some(fds), Some(map)) = (parent_fds, stdio) {
        for (slot, &src_fd) in map.iter().enumerate() {
            if src_fd >= 0 && (src_fd as usize) < crate::kernel::posix::MAX_FD_PER_TASK {
                let fd_entry = fds[src_fd as usize];
                t.fd_table[slot] = fd_entry;
                if fd_entry.desc_idx.is_some() {
                    retained[slot] = fd_entry;
                    has_retained = true;
                }
            }
        }
    }
    let mut name = [0u8; 16];
    let b = name_str.as_bytes();
    let len = b.len().min(15);
    name[0..len].copy_from_slice(&b[0..len]);
    t.name = name;

    t.stack_base = kernel_stack_phys as u64;
    t.stack_pages = TASK_STACK_PAGES;
    t.state = if has_retained {
        TaskState::Blocked
    } else {
        TaskState::Ready
    };
    t.priority = prio;
    t.time_slice_ticks = match prio {
        TaskPriority::High => 20,
        TaskPriority::Normal => 10,
        TaskPriority::Low => 5,
        TaskPriority::Idle => 1,
    };
    t.ticks_remaining = t.time_slice_ticks;
    t.cpu_affinity = !0;
    t.last_cpu = best_cpu as u32;
    t.is_user = true;
    t.fs_base = initial_fs_base;
    let brk_aslr = 0x0000_0000_1000_0000u64 + aslr_page_offset(4096);
    t.brk_start = brk_aslr;
    t.brk_current = brk_aslr;
    let (t_uid, t_gid, home_buf, home_len) = match account_override {
        Some((uid, gid, buf, len)) => (uid, gid, buf, len),
        None => {
            // Identity inheritance: a spawned child runs as its
            // parent task's user, not the globally active profile
            // (which may have switched since the parent spawned).
            // Only parentless spawns (boot/demo paths) fall back to
            // the active profile.
            match parent_identity {
                Some(v) => v,
                None => {
                    let account = crate::kernel::accounts::local();
                    let mut tmp = [0u8; 28];
                    let h = account.home(&mut tmp);
                    let mut buf = [0u8; 64];
                    buf[..h.len()].copy_from_slice(h.as_bytes());
                    (account.uid, account.gid, buf, h.len())
                }
            }
        }
    };
    t.uid = t_uid;
    t.gid = t_gid;
    t.cwd[..home_len].copy_from_slice(&home_buf[..home_len]);
    t.cwd_len = home_len;
    t.home = home_buf;
    t.home_len = home_len;
    // Capabilities derive from the verified bundle manifest, never
    // blanket-granted: generic/unsigned spawns receive none. GUI
    // bundles (signature-verified before launch) get the hardware caps
    // GUI presentation needs; the SYSADMIN manifest bit (only issuable
    // at System scope) maps to PURPLE_CAP_SYS_ADMIN.
    let manifest_caps = native.as_ref().map(|c| c.capabilities).unwrap_or(0);
    t.cap_mask = if manifest_caps & crate::kernel::apapplication::NETWORK != 0 {
        crate::kernel::purple_abi::PURPLE_CAP_RAW_NET
    } else {
        0
    } | if manifest_caps & crate::kernel::apapplication::GUI != 0 {
        crate::kernel::purple_abi::PURPLE_CAP_DIRECT_GPU
            | crate::kernel::purple_abi::PURPLE_CAP_DIRECT_AUDIO
            | crate::kernel::purple_abi::PURPLE_CAP_MULTI_CORE
    } else {
        0
    } | if manifest_caps & crate::kernel::apapplication::SYSADMIN != 0
        && native.is_some_and(|c| c.scope == crate::kernel::apapplication::Scope::System)
    {
        // U-01: SYSADMIN is only honored at proven System placement.
        crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN
    } else {
        0
    };
    t.native = native;
    t.cr3 = pml4 as u64;
    t.owns_cr3 = true;
    t.kpti = crate::mm::vmm::create_kpti_user_pml4(pml4).unwrap_or_default();

    unsafe {
        let mut sp = kernel_stack_top as *mut u64;

        sp = sp.sub(1);
        *sp = user_rsp;
        sp = sp.sub(1);
        *sp = user_rip;

        sp = sp.sub(1);
        *sp = user_task_trampoline as *const () as usize as u64;

        sp = sp.sub(1);
        *sp = 0x202; // RFLAGS with IF enabled
        sp = sp.sub(1);
        *sp = 0; // RBX
        sp = sp.sub(1);
        *sp = 0; // RBP
        sp = sp.sub(1);
        *sp = 0; // R12
        sp = sp.sub(1);
        *sp = 0; // R13
        sp = sp.sub(1);
        *sp = 0; // R14
        sp = sp.sub(1);
        *sp = 0; // R15

        t.rsp = sp as u64;
    }

    drop(s);
    if has_retained {
        crate::kernel::posix::retain_fd_table_refs(&mut retained);
        let mut s = SCHED.lock();
        if s.tasks[idx].id == tid && s.tasks[idx].state == TaskState::Blocked {
            s.tasks[idx].state = TaskState::Ready;
        }
    }
    crate::kernel::smp::broadcast_resched();
    Some(tid)
}

pub fn spawn_user_task(
    name_str: &str,
    _entry: extern "C" fn(*mut u8),
    _arg: *mut u8,
    prio: TaskPriority,
) -> Option<u32> {
    spawn_user_program(name_str, &DEFAULT_USER_WORKER_CODE, prio)
}

#[inline(always)]
pub fn get_current_cpu() -> usize {
    crate::kernel::smp::get_cpu_id()
}

pub fn get_current_task_id() -> u32 {
    let cpu_id = get_current_cpu();
    let s = SCHED.lock();
    if let Some(idx) = s.current[cpu_id] {
        s.tasks[idx].id
    } else {
        0
    }
}

pub fn current_native() -> Option<(u32, NativeContext)> {
    let cpu = get_current_cpu();
    let scheduler = SCHED.lock();
    let task = &scheduler.tasks[scheduler.current[cpu]?];
    Some((task.id, task.native?))
}

pub fn set_current_account(uid: u16, gid: u16, home: &str) {
    let cpu = get_current_cpu();
    let mut scheduler = SCHED.lock();
    let Some(index) = scheduler.current[cpu] else { return; };
    let task = &mut scheduler.tasks[index];
    task.uid = uid;
    task.gid = gid;
    task.cwd.fill(0);
    let length = home.len().min(task.cwd.len() - 1);
    task.cwd[..length].copy_from_slice(&home.as_bytes()[..length]);
    task.cwd_len = length;
    task.home.fill(0);
    task.home[..length].copy_from_slice(&home.as_bytes()[..length]);
    task.home_len = length;
}

/// Returns the current task's identity home (`(bytes, len)`), the basis
/// for per-user filesystem isolation checks.
pub fn current_home() -> ([u8; 64], usize) {
    let cpu = get_current_cpu();
    let s = SCHED.lock();
    match s.current[cpu] {
        Some(i) => (s.tasks[i].home, s.tasks[i].home_len),
        None => ([0; 64], 0),
    }
}

/// Returns the UID of the live task with `id`, if any.
pub fn task_uid_by_id(id: u32) -> Option<u16> {
    let s = SCHED.lock();
    s.tasks
        .iter()
        .find(|t| t.id == id && t.state != TaskState::Unused)
        .map(|t| t.uid)
}

pub fn native_alive(id: u32) -> bool {
    SCHED.lock().tasks.iter().any(|task| {
        task.id == id
            && task.native.is_some()
            && !matches!(task.state, TaskState::Unused | TaskState::Terminated)
    })
}

pub fn reap_native() {
    // K-07: reap ANY terminated orphan (native or POSIX) whose parent
    // is gone; zombies with a live parent stay for wait4. Previously
    // non-native orphans leaked slots until spawn pressure.
    let mut scheduler = SCHED.lock();
    for index in 0..MAX_TASKS {
        if scheduler.tasks[index].state != TaskState::Terminated
            || scheduler.current.contains(&Some(index))
        {
            continue;
        }
        let ppid = scheduler.tasks[index].ppid;
        if ppid != 0
            && scheduler.tasks.iter().any(|parent| {
                parent.id == ppid && !matches!(parent.state, TaskState::Unused | TaskState::Terminated)
            })
        {
            continue;
        }
        reclaim_task_at(&mut scheduler, index);
        let task = &mut scheduler.tasks[index];
        task.native = None;
        task.native_heap = alloc::vec::Vec::new();
        task.state = TaskState::Unused;
    }
}

pub fn get_current_task_index() -> Option<usize> {
    let cpu_id = get_current_cpu();
    SCHED.lock().current[cpu_id]
}

pub fn yield_now() {
    schedule();
}

pub fn sleep(ticks: u64) {
    let cpu_id = get_current_cpu();
    let mut s = SCHED.lock();
    if let Some(cur_idx) = s.current[cpu_id] {
        let now = s.ticks;
        s.tasks[cur_idx].sleep_until_ticks = now + ticks;
        s.tasks[cur_idx].state = TaskState::Sleeping;
    }
    drop(s);
    schedule();
}

pub fn set_current_fs_base(fs_base: u64) -> Result<(), i64> {
    if fs_base != 0
        && (fs_base < crate::kernel::uaccess::USER_SPACE_MIN
            || fs_base >= crate::kernel::uaccess::USER_SPACE_MAX)
    {
        return Err(-crate::kernel::posix::EFAULT);
    }
    let cpu_id = get_current_cpu();
    {
        let mut s = SCHED.lock();
        if let Some(cur_idx) = s.current[cpu_id] {
            s.tasks[cur_idx].fs_base = fs_base;
        } else {
            return Err(-crate::kernel::posix::ESRCH);
        }
    }
    crate::arch::x86_64::cpu::wrmsr(0xC000_0100, fs_base);
    Ok(())
}

pub fn get_current_fs_base() -> u64 {
    let cpu_id = get_current_cpu();
    let s = SCHED.lock();
    if let Some(cur_idx) = s.current[cpu_id] {
        s.tasks[cur_idx].fs_base
    } else {
        0
    }
}

pub fn spawn_user_thread(
    entry_rip: u64,
    child_rsp: u64,
    fs_base: u64,
    clear_child_tid: u64,
) -> Result<u32, i64> {
    use crate::kernel::posix::{EAGAIN, EFAULT, EINVAL, ENOMEM, ESRCH};
    use crate::kernel::uaccess::{USER_SPACE_MAX, USER_SPACE_MIN, validate_user_range};

    validate_user_range(entry_rip, 1, false)?;
    if child_rsp < USER_SPACE_MIN.saturating_add(8) || child_rsp >= USER_SPACE_MAX {
        return Err(-EINVAL);
    }
    validate_user_range(child_rsp - 8, 8, true)?;
    if fs_base != 0 && (fs_base < USER_SPACE_MIN || fs_base >= USER_SPACE_MAX) {
        return Err(-EFAULT);
    }
    if clear_child_tid != 0 {
        validate_user_range(clear_child_tid, 4, true)?;
    }

    let kernel_stack_phys = alloc_frames(TASK_STACK_PAGES).ok_or(-ENOMEM)?;
    let kernel_stack_top = kernel_stack_phys + TASK_STACK_SIZE;

    let cpu_id = get_current_cpu();
    let (tid, idx) = {
        let mut s = SCHED.lock();
        let cur_idx = match s.current[cpu_id] {
            Some(i) => i,
            None => {
                drop(s);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                return Err(-ESRCH);
            }
        };
        let parent_id = s.tasks[cur_idx].id;
        let parent_cr3 = s.tasks[cur_idx].cr3;
        let parent_pgid = s.tasks[cur_idx].pgid;
        let parent_sid = s.tasks[cur_idx].sid;
        let parent_uid = s.tasks[cur_idx].uid;
        let parent_gid = s.tasks[cur_idx].gid;
        let parent_cwd = s.tasks[cur_idx].cwd;
        let parent_cwd_len = s.tasks[cur_idx].cwd_len;
        let parent_home = s.tasks[cur_idx].home;
        let parent_home_len = s.tasks[cur_idx].home_len;
        let parent_umask = s.tasks[cur_idx].umask;
        let parent_brk_start = s.tasks[cur_idx].brk_start;
        let parent_brk_current = s.tasks[cur_idx].brk_current;
        let parent_cap_mask = s.tasks[cur_idx].cap_mask;
        let parent_cgroup = s.tasks[cur_idx].cgroup_id;
        let parent_native = s.tasks[cur_idx].native;
        let parent_prio = s.tasks[cur_idx].priority;
        let parent_name = s.tasks[cur_idx].name;
        let parent_fds = s.tasks[cur_idx].fd_table;
        let parent_vmas = s.tasks[cur_idx].vmas;

        if parent_cr3 == 0 {
            drop(s);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return Err(-EINVAL);
        }
        // U-02: per-user task quota for clone/thread spawns.
        if parent_uid != 0 && uid_live_count_locked(&s, parent_uid) >= MAX_TASKS_PER_UID {
            drop(s);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return Err(-EAGAIN);
        }

        let idx = match alloc_task_slot(&mut s) {
            Some(i) => i,
            None => {
                drop(s);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                return Err(-EAGAIN);
            }
        };
        let tid = s.next_id;
        let Some(next_id) = tid.checked_add(1) else {
            drop(s);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return Err(-EAGAIN);
        };
        s.next_id = next_id;

        s.tasks[idx] = Task::empty();
        let t = &mut s.tasks[idx];
        t.id = tid;
        t.name = parent_name;
        t.stack_base = kernel_stack_phys as u64;
        t.stack_pages = TASK_STACK_PAGES;
        // Hold in Blocked state until clear_child_tid is written below
        t.state = TaskState::Blocked;
        t.priority = parent_prio;
        t.time_slice_ticks = match parent_prio {
            TaskPriority::High => 20,
            TaskPriority::Normal => 10,
            TaskPriority::Low => 5,
            TaskPriority::Idle => 1,
        };
        t.ticks_remaining = t.time_slice_ticks;
        t.cpu_affinity = !0;
        t.last_cpu = cpu_id as u32;
        t.is_user = true;
        t.cr3 = parent_cr3;
        t.owns_cr3 = false;
        t.fs_base = fs_base;
        t.clear_child_tid = clear_child_tid;
        t.ppid = parent_id;
        t.pgid = parent_pgid;
        t.sid = parent_sid;
        t.uid = parent_uid;
        t.gid = parent_gid;
        t.cwd = parent_cwd;
        t.cwd_len = parent_cwd_len;
        t.home = parent_home;
        t.home_len = parent_home_len;
        t.umask = parent_umask;
        t.brk_start = parent_brk_start;
        t.brk_current = parent_brk_current;
        t.cap_mask = parent_cap_mask;
        t.cgroup_id = parent_cgroup;
        t.native = parent_native;
        t.fd_table = parent_fds;
        t.vmas = parent_vmas;

        unsafe {
            let mut sp = kernel_stack_top as *mut u64;
            sp = sp.sub(1);
            *sp = child_rsp;
            sp = sp.sub(1);
            *sp = entry_rip;
            sp = sp.sub(1);
            *sp = user_task_trampoline as *const () as usize as u64;
            sp = sp.sub(1);
            *sp = 0x202; // RFLAGS with IF enabled
            sp = sp.sub(1);
            *sp = 0; // RBX
            sp = sp.sub(1);
            *sp = 0; // RBP
            sp = sp.sub(1);
            *sp = 0; // R12
            sp = sp.sub(1);
            *sp = 0; // R13
            sp = sp.sub(1);
            *sp = 0; // R14
            sp = sp.sub(1);
            *sp = 0; // R15
            t.rsp = sp as u64;
        }
        (tid, idx)
    };

    // Retain shared open file descriptions so child exit won't close parent FDs.
    crate::kernel::posix::retain_fd_table_refs(&mut SCHED.lock().tasks[idx].fd_table);

    if clear_child_tid != 0 {
        let _ = crate::kernel::uaccess::copy_to_user(&tid.to_ne_bytes(), clear_child_tid);
    }

    {
        let mut s = SCHED.lock();
        if s.tasks[idx].id == tid {
            s.tasks[idx].state = TaskState::Ready;
        }
    }
    crate::kernel::smp::broadcast_resched();
    Ok(tid)
}

pub fn spawn_linux_clone_thread(
    entry_rip: u64,
    child_rsp: u64,
    callee_saved: &[u64; 6],
    r9_val: u64,
    fs_base_override: Option<u64>,
    parent_tid_ptr: u64,
    child_tid_ptr: u64,
    clear_child_tid: u64,
) -> Result<u32, i64> {
    use crate::kernel::posix::{EAGAIN, EFAULT, EINVAL, ENOMEM, ESRCH};
    use crate::kernel::uaccess::{USER_SPACE_MAX, USER_SPACE_MIN, validate_user_range};

    validate_user_range(entry_rip, 1, false)?;
    if child_rsp < USER_SPACE_MIN.saturating_add(8) || child_rsp >= USER_SPACE_MAX {
        return Err(-EINVAL);
    }
    validate_user_range(child_rsp - 8, 8, true)?;
    if let Some(fs_base) = fs_base_override {
        if fs_base != 0 && (fs_base < USER_SPACE_MIN || fs_base >= USER_SPACE_MAX) {
            return Err(-EFAULT);
        }
    }
    if parent_tid_ptr != 0 {
        validate_user_range(parent_tid_ptr, 4, true)?;
    }
    if child_tid_ptr != 0 {
        validate_user_range(child_tid_ptr, 4, true)?;
    }
    if clear_child_tid != 0 {
        validate_user_range(clear_child_tid, 4, true)?;
    }

    let mut parent_simd = SimdState::initial();
    unsafe {
        core::arch::asm!("fxsave64 [{}]", in(reg) parent_simd.0.as_mut_ptr(), options(nostack));
    }

    let kernel_stack_phys = alloc_frames(TASK_STACK_PAGES).ok_or(-ENOMEM)?;
    let kernel_stack_top = kernel_stack_phys + TASK_STACK_SIZE;

    let cpu_id = get_current_cpu();
    let (tid, idx) = {
        let mut s = SCHED.lock();
        let cur_idx = match s.current[cpu_id] {
            Some(i) => i,
            None => {
                drop(s);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                return Err(-ESRCH);
            }
        };
        let parent_id = s.tasks[cur_idx].id;
        let parent_cr3 = s.tasks[cur_idx].cr3;
        let parent_pgid = s.tasks[cur_idx].pgid;
        let parent_sid = s.tasks[cur_idx].sid;
        let parent_uid = s.tasks[cur_idx].uid;
        let parent_gid = s.tasks[cur_idx].gid;
        let parent_cwd = s.tasks[cur_idx].cwd;
        let parent_cwd_len = s.tasks[cur_idx].cwd_len;
        let parent_home = s.tasks[cur_idx].home;
        let parent_home_len = s.tasks[cur_idx].home_len;
        let parent_umask = s.tasks[cur_idx].umask;
        let parent_brk_start = s.tasks[cur_idx].brk_start;
        let parent_brk_current = s.tasks[cur_idx].brk_current;
        let parent_cap_mask = s.tasks[cur_idx].cap_mask;
        let parent_cgroup = s.tasks[cur_idx].cgroup_id;
        let parent_native = s.tasks[cur_idx].native;
        let parent_prio = s.tasks[cur_idx].priority;
        let parent_name = s.tasks[cur_idx].name;
        let parent_fds = s.tasks[cur_idx].fd_table;
        let parent_vmas = s.tasks[cur_idx].vmas;
        let parent_fs_base = s.tasks[cur_idx].fs_base;
        let parent_sig_handlers = s.tasks[cur_idx].sig_handlers;
        let parent_sig_restorers = s.tasks[cur_idx].sig_restorers;
        let parent_sig_action_masks = s.tasks[cur_idx].sig_action_masks;
        let parent_sig_action_flags = s.tasks[cur_idx].sig_action_flags;
        let parent_sig_mask = s.tasks[cur_idx].sig_mask;

        if parent_cr3 == 0 {
            drop(s);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return Err(-EINVAL);
        }
        if parent_uid != 0 && uid_live_count_locked(&s, parent_uid) >= MAX_TASKS_PER_UID {
            drop(s);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return Err(-EAGAIN);
        }

        let idx = match alloc_task_slot(&mut s) {
            Some(i) => i,
            None => {
                drop(s);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                return Err(-EAGAIN);
            }
        };
        let tid = s.next_id;
        let Some(next_id) = tid.checked_add(1) else {
            drop(s);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            return Err(-EAGAIN);
        };
        s.next_id = next_id;

        s.tasks[idx] = Task::empty();
        let t = &mut s.tasks[idx];
        t.id = tid;
        t.name = parent_name;
        t.stack_base = kernel_stack_phys as u64;
        t.stack_pages = TASK_STACK_PAGES;
        t.state = TaskState::Blocked;
        t.priority = parent_prio;
        t.time_slice_ticks = match parent_prio {
            TaskPriority::High => 20,
            TaskPriority::Normal => 10,
            TaskPriority::Low => 5,
            TaskPriority::Idle => 1,
        };
        t.ticks_remaining = t.time_slice_ticks;
        t.cpu_affinity = !0;
        t.last_cpu = cpu_id as u32;
        t.is_user = true;
        t.cr3 = parent_cr3;
        t.owns_cr3 = false;
        t.fs_base = fs_base_override.unwrap_or(parent_fs_base);
        t.clear_child_tid = clear_child_tid;
        t.ppid = parent_id;
        t.pgid = parent_pgid;
        t.sid = parent_sid;
        t.uid = parent_uid;
        t.gid = parent_gid;
        t.cwd = parent_cwd;
        t.cwd_len = parent_cwd_len;
        t.home = parent_home;
        t.home_len = parent_home_len;
        t.umask = parent_umask;
        t.brk_start = parent_brk_start;
        t.brk_current = parent_brk_current;
        t.cap_mask = parent_cap_mask;
        t.cgroup_id = parent_cgroup;
        t.native = parent_native;
        t.fd_table = parent_fds;
        t.vmas = parent_vmas;
        t.simd = parent_simd;
        t.sig_handlers = parent_sig_handlers;
        t.sig_restorers = parent_sig_restorers;
        t.sig_action_masks = parent_sig_action_masks;
        t.sig_action_flags = parent_sig_action_flags;
        t.sig_mask = parent_sig_mask;

        unsafe {
            let mut sp = kernel_stack_top as *mut u64;
            sp = sp.sub(1);
            *sp = r9_val;
            sp = sp.sub(1);
            *sp = child_rsp;
            sp = sp.sub(1);
            *sp = entry_rip;
            sp = sp.sub(1);
            *sp = user_clone_trampoline as *const () as usize as u64;
            sp = sp.sub(1);
            *sp = 0x202; // RFLAGS with IF enabled
            sp = sp.sub(1);
            *sp = callee_saved[0]; // RBX
            sp = sp.sub(1);
            *sp = callee_saved[1]; // RBP
            sp = sp.sub(1);
            *sp = callee_saved[2]; // R12
            sp = sp.sub(1);
            *sp = callee_saved[3]; // R13
            sp = sp.sub(1);
            *sp = callee_saved[4]; // R14
            sp = sp.sub(1);
            *sp = callee_saved[5]; // R15
            t.rsp = sp as u64;
        }
        (tid, idx)
    };

    crate::kernel::posix::retain_fd_table_refs(&mut SCHED.lock().tasks[idx].fd_table);

    if parent_tid_ptr != 0 {
        let _ = crate::kernel::uaccess::copy_to_user(&tid.to_ne_bytes(), parent_tid_ptr);
    }
    if child_tid_ptr != 0 && child_tid_ptr != parent_tid_ptr {
        let _ = crate::kernel::uaccess::copy_to_user(&tid.to_ne_bytes(), child_tid_ptr);
    }

    {
        let mut s = SCHED.lock();
        if s.tasks[idx].id == tid {
            s.tasks[idx].state = TaskState::Ready;
        }
    }
    crate::kernel::smp::broadcast_resched();
    Ok(tid)
}

/// Creates a fork child: a deep copy of the caller's address space
/// (`clone_pml4`) and process state, resuming at the parent's post-syscall
/// user RIP/RSP with its callee-saved registers (rbx, rbp, r12-r15) intact
/// and RAX = 0. Unlike `spawn_user_thread` the child owns its own PML4.
pub fn spawn_fork_child(
    entry_rip: u64,
    user_rsp: u64,
    callee_saved: &[u64; 6],
) -> Result<u32, i64> {
    use crate::kernel::posix::{EAGAIN, EINVAL, ENOMEM};
    use crate::kernel::uaccess::{USER_SPACE_MAX, USER_SPACE_MIN, validate_user_range};
    use crate::mm::vmm;

    validate_user_range(entry_rip, 1, false)?;
    if user_rsp < USER_SPACE_MIN.saturating_add(8) || user_rsp >= USER_SPACE_MAX {
        return Err(-EINVAL);
    }
    validate_user_range(user_rsp - 8, 8, true)?;

    // fork() must duplicate the parent's x87/SSE state: the child resumes in
    // userspace with the same FPU registers. The kernel is built without
    // SIMD, so at this point the hardware registers still hold the parent's
    // user state; capture it live (the per-task `simd` field is only refreshed
    // on context switches and may be stale).
    let mut parent_simd = SimdState::initial();
    unsafe {
        core::arch::asm!("fxsave64 [{}]", in(reg) parent_simd.0.as_mut_ptr(), options(nostack));
    }

    let cpu_id = get_current_cpu();
    let parent_cr3: u64 = {
        let s = SCHED.lock();
        let cur_idx = s.current[cpu_id].ok_or(-EINVAL)?;
        if !s.tasks[cur_idx].is_user || s.tasks[cur_idx].cr3 == 0 {
            return Err(-EINVAL);
        }
        s.tasks[cur_idx].cr3
    };
    let cloned = vmm::clone_pml4(parent_cr3 as *mut vmm::PageTable).map_err(|_| -ENOMEM)?;

    let kernel_stack_phys = match alloc_frames(TASK_STACK_PAGES) {
        Some(p) => p,
        None => {
            vmm::destroy_pml4(cloned);
            return Err(-ENOMEM);
        }
    };
    let kernel_stack_top = kernel_stack_phys + TASK_STACK_SIZE;
    #[allow(unused_assignments)]
    let mut fork_cgroup: u16 = 0;
    #[allow(unused_assignments)]
    let mut fork_vma_bytes: u64 = 0;

    let (tid, idx) = {
        let mut s = SCHED.lock();
        let cur_idx = match s.current[cpu_id] {
            Some(i) => i,
            None => {
                drop(s);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                vmm::destroy_pml4(cloned);
                return Err(-EINVAL);
            }
        };
        let parent = &s.tasks[cur_idx];
        let parent_id = parent.id;
        let parent_pgid = parent.pgid;
        let parent_sid = parent.sid;
        let parent_uid = parent.uid;
        let parent_gid = parent.gid;
        let parent_cwd = parent.cwd;
        let parent_cwd_len = parent.cwd_len;
        let parent_home = parent.home;
        let parent_home_len = parent.home_len;
        let parent_umask = parent.umask;
        let parent_brk_start = parent.brk_start;
        let parent_brk_current = parent.brk_current;
        let parent_cap_mask = parent.cap_mask;
        let parent_cgroup = parent.cgroup_id;
        let parent_native = parent.native;
        let parent_prio = parent.priority;
        let parent_name = parent.name;
        let parent_fds = parent.fd_table;
        let parent_vmas = parent.vmas;
        let parent_fs_base = parent.fs_base;
        let parent_affinity = parent.cpu_affinity;
        let parent_sig_handlers = parent.sig_handlers;
        let parent_sig_restorers = parent.sig_restorers;
        let parent_sig_action_masks = parent.sig_action_masks;
        let parent_sig_action_flags = parent.sig_action_flags;
        let parent_sig_mask = parent.sig_mask;

        // U-02: per-user task + memory quotas for fork. The child
        // gets its own address-space copy, charged at the parent's
        // VMA footprint; check before consuming a slot.
        if parent_uid != 0 {
            let child_bytes: u64 = parent_vmas
                .iter()
                .filter(|v| v.in_use)
                .map(|v| v.end.saturating_sub(v.start))
                .sum();
            if uid_live_count_locked(&s, parent_uid) >= MAX_TASKS_PER_UID
                || uid_mem_used_locked(&s, parent_uid).saturating_add(child_bytes)
                    > PER_UID_MEM_LIMIT
            {
                drop(s);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                vmm::destroy_pml4(cloned);
                return Err(-EAGAIN);
            }
        }

        let idx = match alloc_task_slot(&mut s) {
            Some(i) => i,
            None => {
                drop(s);
                let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
                vmm::destroy_pml4(cloned);
                return Err(-EAGAIN);
            }
        };
        let tid = s.next_id;
        let Some(next_id) = tid.checked_add(1) else {
            drop(s);
            let _ = free_frames(kernel_stack_phys, TASK_STACK_PAGES);
            vmm::destroy_pml4(cloned);
            return Err(-EAGAIN);
        };
        s.next_id = next_id;

        s.tasks[idx] = Task::empty();
        let t = &mut s.tasks[idx];
        t.id = tid;
        t.name = parent_name;
        t.stack_base = kernel_stack_phys as u64;
        t.stack_pages = TASK_STACK_PAGES;
        t.state = TaskState::Blocked;
        t.priority = parent_prio;
        t.time_slice_ticks = match parent_prio {
            TaskPriority::High => 20,
            TaskPriority::Normal => 10,
            TaskPriority::Low => 5,
            TaskPriority::Idle => 1,
        };
        t.ticks_remaining = t.time_slice_ticks;
        t.cpu_affinity = parent_affinity;
        t.last_cpu = cpu_id as u32;
        t.is_user = true;
        t.cr3 = cloned as u64;
        t.owns_cr3 = true;
        t.fs_base = parent_fs_base;
        t.clear_child_tid = 0;
        t.ppid = parent_id;
        t.pgid = parent_pgid;
        t.sid = parent_sid;
        t.uid = parent_uid;
        t.gid = parent_gid;
        t.cwd = parent_cwd;
        t.cwd_len = parent_cwd_len;
        t.home = parent_home;
        t.home_len = parent_home_len;
        t.umask = parent_umask;
        t.brk_start = parent_brk_start;
        t.brk_current = parent_brk_current;
        t.cap_mask = parent_cap_mask;
        t.cgroup_id = parent_cgroup;
        t.native = parent_native;
        t.fd_table = parent_fds;
        t.vmas = parent_vmas;
        t.simd = parent_simd;
        // Fork semantics: the child inherits handlers/mask but no pending
        // signals, and starts with a clean syscall/cpu accounting slate
        // (Task::empty above already zeroed the counters).
        t.sig_handlers = parent_sig_handlers;
        t.sig_restorers = parent_sig_restorers;
        t.sig_action_masks = parent_sig_action_masks;
        t.sig_action_flags = parent_sig_action_flags;
        t.sig_mask = parent_sig_mask;
        t.sig_pending = 0;
        fork_cgroup = parent_cgroup;
        fork_vma_bytes = parent_vmas
            .iter()
            .filter(|v| v.in_use)
            .map(|v| v.end.saturating_sub(v.start))
            .sum();
        t.user_mem_bytes = fork_vma_bytes; // U-02: child charged for its copy

        unsafe {
            let mut sp = kernel_stack_top as *mut u64;
            sp = sp.sub(1);
            *sp = user_rsp;
            sp = sp.sub(1);
            *sp = entry_rip;
            sp = sp.sub(1);
            *sp = user_fork_trampoline as *const () as usize as u64;
            sp = sp.sub(1);
            *sp = 0x202; // RFLAGS with IF enabled
            sp = sp.sub(1);
            *sp = callee_saved[0]; // RBX
            sp = sp.sub(1);
            *sp = callee_saved[1]; // RBP
            sp = sp.sub(1);
            *sp = callee_saved[2]; // R12
            sp = sp.sub(1);
            *sp = callee_saved[3]; // R13
            sp = sp.sub(1);
            *sp = callee_saved[4]; // R14
            sp = sp.sub(1);
            *sp = callee_saved[5]; // R15
            t.rsp = sp as u64;
        }
        (tid, idx)
    };

    crate::kernel::posix::retain_fd_table_refs(&mut SCHED.lock().tasks[idx].fd_table);

    // The cloned VMAs are new mappings in the child's cgroup accounting.
    if fork_vma_bytes > 0 {
        let _ = crate::kernel::containers::charge_memory(fork_cgroup, fork_vma_bytes);
    }

    {
        let mut s = SCHED.lock();
        if s.tasks[idx].id == tid {
            s.tasks[idx].state = TaskState::Ready;
        }
    }
    crate::kernel::smp::broadcast_resched();
    Ok(tid)
}

pub fn exit() -> ! {
    exit_with_code(0)
}

pub fn exit_with_code(code: i32) -> ! {
    let cpu_id = get_current_cpu();
    let mut s = SCHED.lock();
    let mut fd_indices = [None; crate::kernel::posix::MAX_FD_PER_TASK];
    let mut clear_tid: u64 = 0;
    let mut self_tid: u32 = 0;
    if let Some(cur_idx) = s.current[cpu_id] {
        let tid = s.tasks[cur_idx].id;
        self_tid = tid;
        clear_tid = s.tasks[cur_idx].clear_child_tid;
        s.tasks[cur_idx].clear_child_tid = 0;
        s.tasks[cur_idx].exit_code = code;
        s.tasks[cur_idx].is_zombie = true;
        s.tasks[cur_idx].state = TaskState::Terminated;
        fd_indices = crate::kernel::posix::take_fd_indices(&mut s.tasks[cur_idx].fd_table);
        if tid != 0 {
            crate::kernel::events::unsubscribe(tid);
            crate::kernel::purple_abi::release_fb_for_task(tid);
        }
        // Do NOT free stack while still executing on it; alloc_task_slot/wait4 reaps it safely
    }
    drop(s);
    // K-07: reclaim this task's channels/timers/SHM attachments and
    // any releases queued by reclaim_task_at (SCHED no longer held).
    if self_tid != 0 {
        crate::kernel::purple_abi::release_task_resources(self_tid);
        crate::kernel::posix::release_futex_for_task(self_tid);
    }
    crate::kernel::purple_abi::drain_pending_releases();
    if clear_tid != 0 {
        if crate::kernel::uaccess::validate_user_range(clear_tid, 4, true).is_ok() {
            let _ = crate::kernel::uaccess::copy_to_user(&0u32.to_ne_bytes(), clear_tid);
            let _ = crate::kernel::posix::posix_futex(clear_tid, 1, 1);
        }
    }
    crate::kernel::posix::release_fd_indices(&fd_indices);
    schedule();
    // SYSCALL entry clears IF (SFMASK) and this path never returns via
    // SYSRET to restore it. If schedule() found no ready task, the CPU
    // would park here with interrupts off: PIT ticks and device IRQs
    // (the BSP's only wake sources) could never fire, freezing the
    // whole system. Re-enable interrupts so the timer/input IRQs wake
    // the CPU and the scheduler can move on.
    crate::arch::x86_64::cpu::sti();
    loop {
        hlt();
    }
}

pub fn kill(task_id: u32) -> Result<(), &'static str> {
    if task_id == 1 {
        return Err("Cannot kill kernel main");
    }
    let mut s = SCHED.lock();
    for i in 0..MAX_TASKS {
        if s.tasks[i].id == task_id
            && s.tasks[i].state != TaskState::Terminated
            && s.tasks[i].state != TaskState::Unused
        {
            if s.tasks[i].native.is_some() {
                // Native apps die at their next syscall boundary (see
                // kill_native), not in place mid-syscall.
                s.tasks[i].force_exit = true;
                if s.tasks[i].state == TaskState::Sleeping {
                    s.tasks[i].state = TaskState::Ready;
                    s.tasks[i].sleep_until_ticks = 0;
                }
            } else {
                s.tasks[i].state = TaskState::Terminated;
            }
            drop(s);
            crate::kernel::smp::broadcast_resched();
            return Ok(());
        }
    }
    Err("Task not found")
}

pub fn suspend_task(task_id: u32) -> Result<(), &'static str> {
    if task_id <= 2 {
        return Err("Cannot pause kernel_main or idle");
    }
    let mut is_self = false;
    {
        let mut s = SCHED.lock();
        let cpu = get_current_cpu();
        let cur_idx = s.current[cpu];
        let mut found = false;
        for i in 0..MAX_TASKS {
            if s.tasks[i].id == task_id
                && !matches!(s.tasks[i].state, TaskState::Unused | TaskState::Terminated)
            {
                s.tasks[i].state = TaskState::Stopped;
                is_self = cur_idx == Some(i);
                found = true;
                break;
            }
        }
        if !found {
            return Err("Task not found");
        }
    }
    if is_self {
        schedule();
    } else {
        crate::kernel::smp::broadcast_resched();
    }
    Ok(())
}

pub fn resume_task(task_id: u32) -> Result<(), &'static str> {
    let mut s = SCHED.lock();
    for i in 0..MAX_TASKS {
        if s.tasks[i].id == task_id && s.tasks[i].state == TaskState::Stopped {
            s.tasks[i].state = TaskState::Ready;
            drop(s);
            crate::kernel::smp::broadcast_resched();
            return Ok(());
        }
    }
    Err("Paused task not found")
}

/// Terminate an application task without exposing kernel worker tasks to the UI.
pub fn kill_native(task_id: u32) -> Result<(), &'static str> {
    if task_id == 0 {
        return Err("Invalid application task");
    }
    // Deferred kill: flag the task and wake it; it terminates itself at
    // the next syscall boundary (see syscall_dispatch epilogue), so any
    // kernel locks it holds mid-syscall are released by unwinding its
    // own handler rather than leaked by an in-place termination.
    let mut scheduler = SCHED.lock();
    let Some(task) = scheduler.tasks.iter_mut().find(|task| {
        task.id == task_id
            && task.native.is_some()
            && !matches!(task.state, TaskState::Unused | TaskState::Terminated)
    }) else {
        return Err("Application task not found");
    };
    task.force_exit = true;
    // K-07: wake Stopped tasks too — a stopped task never reaches a
    // syscall boundary, so without this the deferred kill never fires.
    if matches!(task.state, TaskState::Sleeping | TaskState::Stopped) {
        task.state = TaskState::Ready;
        task.sleep_until_ticks = 0;
    }
    drop(scheduler);
    crate::kernel::smp::broadcast_resched();
    Ok(())
}

/// Mark the calling task as inside a syscall (dispatch wrapper entry).
pub fn syscall_enter() {
    let cpu_id = get_current_cpu();
    let mut s = SCHED.lock();
    if let Some(cur) = s.current[cpu_id] {
        s.tasks[cur].in_syscall = true;
    }
}

/// Dispatch epilogue: clear in_syscall, then honor a pending deferred
/// kill by exiting through the normal, lock-unwinding exit path.
pub fn syscall_exit_check() {
    let cpu_id = get_current_cpu();
    let force = {
        let mut s = SCHED.lock();
        match s.current[cpu_id] {
            Some(cur) => {
                s.tasks[cur].in_syscall = false;
                s.tasks[cur].force_exit
            }
            None => false,
        }
    };
    if force {
        exit_with_code(137);
    }
    // K-07: opportunistically drain deferred resource releases here
    // (post-handler, locks unwound) for tasks reclaimed via wait4 /
    // slot pressure whose owners never exited through exit_with_code.
    crate::kernel::purple_abi::drain_pending_releases();
}

pub fn native_snapshot(output: &mut [NativeTaskInfo]) -> usize {
    let scheduler = SCHED.lock();
    let mut count = 0;
    for task in scheduler.tasks.iter() {
        if let Some(native) = task.native {
            if !matches!(task.state, TaskState::Unused | TaskState::Terminated)
                && count < output.len()
            {
                output[count] = NativeTaskInfo {
                    id: task.id,
                    app_id: Some(native.app_id),
                    state: task.state,
                };
                count += 1;
            }
        }
    }
    count
}

#[inline]
fn effective_priority(task: &Task, now: u64) -> TaskPriority {
    let waited = now.saturating_sub(task.ready_since_tick);
    match task.priority {
        TaskPriority::High => TaskPriority::High,
        TaskPriority::Normal => {
            if waited >= 40 {
                TaskPriority::High
            } else {
                TaskPriority::Normal
            }
        }
        TaskPriority::Low => {
            if waited >= 160 {
                TaskPriority::High
            } else if waited >= 80 {
                TaskPriority::Normal
            } else {
                TaskPriority::Low
            }
        }
        TaskPriority::Idle => TaskPriority::Idle,
    }
}

#[inline]
fn prio_rank(prio: TaskPriority) -> u8 {
    match prio {
        TaskPriority::Idle => 0,
        TaskPriority::Low => 1,
        TaskPriority::Normal => 2,
        TaskPriority::High => 3,
    }
}

#[inline]
fn cpu_allowed(affinity: u64, cpu_id: usize) -> bool {
    affinity == 0 || (affinity & (1u64 << cpu_id)) != 0
}

fn pick_next(s: &mut SchedState, cpu_id: usize) -> Option<usize> {
    let now = s.ticks;

    // Wake sleeping tasks. `sleep()` drops the scheduler lock before
    // calling `schedule()`, so a sleeping task may still be executing on
    // its CPU. Waking it on *another* CPU in that window would resume it
    // from its stale saved context and run the same task twice,
    // corrupting its kernel stack. Its own CPU may wake it (it simply
    // continues); other CPUs must wait until it has switched out.
    for i in 0..MAX_TASKS {
        if s.tasks[i].state == TaskState::Sleeping && now >= s.tasks[i].sleep_until_ticks {
            let running_elsewhere =
                (0..MAX_CPUS).any(|c| c != cpu_id && s.current[c] == Some(i));
            if running_elsewhere {
                continue;
            }
            s.tasks[i].state = TaskState::Ready;
            s.tasks[i].ready_since_tick = now;
        }
    }

    // Pick highest effective-priority ready task (with anti-starvation aging),
    // preferring cache-affine `last_cpu` first.
    for prio in [
        TaskPriority::High,
        TaskPriority::Normal,
        TaskPriority::Low,
        TaskPriority::Idle,
    ] {
        let start = s.current[cpu_id].map_or(0, |index| (index + 1) % MAX_TASKS);
        for offset in 0..MAX_TASKS {
            let i = (start + offset) % MAX_TASKS;
            if s.tasks[i].state == TaskState::Ready
                && effective_priority(&s.tasks[i], now) == prio
                && s.tasks[i].last_cpu as usize == cpu_id
                && cpu_allowed(s.tasks[i].cpu_affinity, cpu_id)
            {
                return Some(i);
            }
        }
        for offset in 0..MAX_TASKS {
            let i = (start + offset) % MAX_TASKS;
            if s.tasks[i].state == TaskState::Ready
                && effective_priority(&s.tasks[i], now) == prio
                && cpu_allowed(s.tasks[i].cpu_affinity, cpu_id)
            {
                return Some(i);
            }
        }
    }

    // Current task can continue if ready
    if let Some(cur) = s.current[cpu_id] {
        if s.tasks[cur].state == TaskState::Running {
            return Some(cur);
        }
    }

    None
}

static SMP_BALANCE_TICKS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn schedule() {
    if (SMP_BALANCE_TICKS.fetch_add(1, core::sync::atomic::Ordering::Relaxed) & 63) == 63 {
        let _ = smp_balance_once();
    }
    let cpu_id = get_current_cpu();
    crate::sync::rcu_quiescent_state(cpu_id);
    // switch_context abandons the SCHED guard and releases the raw lock word
    // itself, so the guard's saved RFLAGS are never restored. The `popfq` in
    // switch.s restores the flags pushed when *this* task was switched out,
    // which are always IF=0 (the switch happens with SCHED held). Capture the
    // caller's real interrupt state here and re-establish it once this task is
    // resumed below, so yielding with IF=1 never returns with IRQs disabled.
    let saved_flags = crate::arch::x86_64::cpu::read_rflags();
    let mut s = SCHED.lock();

    let cur_idx_opt = s.current[cpu_id];
    // A force-exit task caught inside a syscall keeps running until its
    // handler returns to the dispatch epilogue, so the locks it holds
    // unwind normally instead of being stranded by a context switch.
    // Sleeping tasks are exempt (their handlers dropped locks before
    // sleeping and resume at the boundary when woken).
    if let Some(cur) = cur_idx_opt {
        let t = &s.tasks[cur];
        if t.force_exit && t.in_syscall && t.state != TaskState::Sleeping {
            return;
        }
    }
    let next_idx_opt = pick_next(&mut s, cpu_id);

    let next_idx = match next_idx_opt {
        Some(idx) => idx,
        None => return, // Idle or continue
    };

    if cur_idx_opt == Some(next_idx) {
        // Re-picked (e.g. a sleeper woken on its own CPU before switching
        // out): it is executing, so it is Running, not Ready/Sleeping.
        s.tasks[next_idx].state = TaskState::Running;
        return;
    }

    // Kernel code is compiled without SIMD. Preserve user x87 and SSE state
    // while switching tasks, including the first entry into userspace.
    unsafe {
        if let Some(current) = cur_idx_opt.filter(|&i| s.tasks[i].is_user) {
            let state = s.tasks[current].simd.0.as_mut_ptr();
            core::arch::asm!("fxsave64 [{}]", in(reg) state, options(nostack));
        }
        if s.tasks[next_idx].is_user {
            let state = s.tasks[next_idx].simd.0.as_ptr();
            core::arch::asm!("fxrstor64 [{}]", in(reg) state, options(nostack));
        }
    }

    let mut old_rsp_ptr: *mut u64 = core::ptr::null_mut();
    let new_rsp: u64 = s.tasks[next_idx].rsp;

    let now_tick = s.ticks;
    if let Some(cur_idx) = cur_idx_opt {
        if s.tasks[cur_idx].state == TaskState::Running {
            s.tasks[cur_idx].state = TaskState::Ready;
            s.tasks[cur_idx].ready_since_tick = now_tick;
        }
        old_rsp_ptr = &mut s.tasks[cur_idx].rsp as *mut u64;
    }

    s.tasks[next_idx].state = TaskState::Running;
    s.tasks[next_idx].ready_since_tick = now_tick;
    let policy_slice = crate::kernel::topology_sched::time_slice_for(s.tasks[next_idx].priority) as u32;
    s.tasks[next_idx].time_slice_ticks = policy_slice.max(1);
    s.tasks[next_idx].ticks_remaining = s.tasks[next_idx].time_slice_ticks;
    s.tasks[next_idx].last_cpu = cpu_id as u32;
    s.current[cpu_id] = Some(next_idx);

    let new_cr3: u64 = s.tasks[next_idx].cr3;
    let target_cr3 = if new_cr3 != 0 {
        new_cr3
    } else {
        crate::mm::vmm::get_kernel_pml4() as u64
    };
    if target_cr3 != 0 {
        let cur_cr3 = crate::arch::x86_64::cpu::read_cr3();
        if cur_cr3 != target_cr3 {
            crate::arch::x86_64::cpu::write_cr3(target_cr3);
        }
    }
    crate::arch::x86_64::cpu::wrmsr(0xC000_0100, s.tasks[next_idx].fs_base);

    let raw_lock = SCHED.raw_lock_ptr();
    let kernel_stack_top = if s.tasks[next_idx].stack_base != 0 {
        s.tasks[next_idx].stack_base + TASK_STACK_SIZE as u64
    } else {
        crate::arch::x86_64::gdt::get_default_stack_top(cpu_id)
    };
    crate::arch::x86_64::gdt::set_tss_rsp0(cpu_id, kernel_stack_top);
    crate::kernel::syscall::set_per_cpu_kernel_stack(cpu_id, kernel_stack_top);

    core::mem::forget(s);

    unsafe {
        if !old_rsp_ptr.is_null() {
            switch_context(old_rsp_ptr, new_rsp, raw_lock);
        } else {
            let mut discard_prev_rsp: u64 = 0;
            switch_context(&mut discard_prev_rsp, new_rsp, raw_lock);
        }
    }
    // Resumed on this task's own stack: switch.s already released SCHED for
    // the task that switched away. Re-establish the interrupt state this task
    // had before it entered schedule() (popfq left us at the switch-out flags,
    // i.e. IF=0).
    crate::arch::x86_64::cpu::restore_interrupts(saved_flags);
}

static SCHED_TICKS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn get_ticks() -> u64 {
    SCHED_TICKS.load(core::sync::atomic::Ordering::Relaxed)
}

pub fn timer_tick() {
    let cpu_id = get_current_cpu();
    let mut s = SCHED.lock();
    // Each CPU can have its own timer IRQ (PIT on the BSP plus one LAPIC
    // timer per CPU), so advancing the shared tick on every one of them makes
    // time run N times too fast and sleep()/tick-based timeouts shrink with
    // the CPU count. The BSP (CPU 0 by kernel convention) is the single
    // timekeeper for the global clock; per-CPU preemption accounting below
    // still runs on every CPU.
    if cpu_id == 0 {
        s.ticks += 1;
        SCHED_TICKS.store(s.ticks, core::sync::atomic::Ordering::Relaxed);
    }

    let mut needs_sched = false;
    if let Some(cur_idx) = s.current[cpu_id] {
        s.tasks[cur_idx].cpu_ticks = s.tasks[cur_idx].cpu_ticks.saturating_add(1);
        if s.tasks[cur_idx].ticks_remaining > 0 {
            s.tasks[cur_idx].ticks_remaining -= 1;
        }
        if s.tasks[cur_idx].ticks_remaining == 0 {
            needs_sched = true;
        } else {
            let cur_prio = s.tasks[cur_idx].priority;
            let now = s.ticks;
            for t in s.tasks.iter() {
                if t.state == TaskState::Sleeping
                    && now >= t.sleep_until_ticks
                    && prio_rank(t.priority) > prio_rank(cur_prio)
                    && cpu_allowed(t.cpu_affinity, cpu_id)
                {
                    needs_sched = true;
                    break;
                }
            }
        }
    }
    drop(s);

    crate::kernel::purple_abi::on_timer_tick();

    if needs_sched {
        schedule();
    }
}

pub fn active_task_count() -> usize {
    let s = SCHED.lock();
    s.tasks.iter().filter(|t| t.state != TaskState::Unused).count()
}

/// Return the active cgroup ID of the currently executing task (0 = root cgroup).
pub fn current_cgroup_id() -> u16 {
    let s = SCHED.lock();
    let cpu = crate::kernel::smp::get_cpu_id().min(MAX_CPUS - 1);
    if let Some(idx) = s.current[cpu] {
        if idx < MAX_TASKS
            && s.tasks[idx].state != TaskState::Unused
            && s.tasks[idx].state != TaskState::Terminated
        {
            return s.tasks[idx].cgroup_id;
        }
    }
    0
}


/// Periodic SMP work-stealing / load balancer.
/// Balances Ready tasks that have no strict single-CPU affinity across online CPUs
/// by migrating excess ready tasks away from the busiest CPU to idle/light CPUs.
pub fn smp_balance_once() -> usize {
    let mut s = SCHED.lock();
    let online = s.current.iter().filter(|c| c.is_some()).count().max(1).min(MAX_CPUS);
    if online <= 1 {
        return 0;
    }
    let mut loads = [0usize; MAX_CPUS];
    for t in s.tasks.iter() {
        if t.state == TaskState::Ready || t.state == TaskState::Running {
            let cpu = (t.last_cpu as usize).min(online - 1);
            loads[cpu] += 1;
        }
    }
    let mut busiest = 0usize;
    let mut lightest = 0usize;
    for c in 1..online {
        if loads[c] > loads[busiest] {
            busiest = c;
        }
        if loads[c] < loads[lightest] {
            lightest = c;
        }
    }
    if loads[busiest] <= loads[lightest] + 1 {
        return 0;
    }
    let mut topo_loads = [0usize; crate::kernel::topology_sched::MAX_TOPO_CPUS];
    for c in 0..online.min(crate::kernel::topology_sched::MAX_TOPO_CPUS) {
        topo_loads[c] = loads[c];
    }
    let mut migrated = 0usize;
    for t in s.tasks.iter_mut() {
        if t.state != TaskState::Ready {
            continue;
        }
        if (t.last_cpu as usize) != busiest {
            continue;
        }
        let target = crate::kernel::topology_sched::select_best_cpu(
            t.cpu_affinity,
            busiest,
            t.priority,
            online,
            &topo_loads,
        );
        if target != busiest && cpu_allowed(t.cpu_affinity, target) && loads[busiest] > loads[target] + 1 {
            t.last_cpu = target as u32;
            migrated += 1;
            loads[busiest] -= 1;
            loads[target] += 1;
            if target < topo_loads.len() {
                topo_loads[target] = loads[target];
            }
            if busiest < topo_loads.len() {
                topo_loads[busiest] = loads[busiest];
            }
            if loads[busiest] <= loads[lightest] + 1 {
                break;
            }
        }
    }
    migrated
}
