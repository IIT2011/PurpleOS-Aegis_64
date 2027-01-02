.code64
.section .text
.global switch_context
.type switch_context, @function

/*
 * switch_context(uint64_t **old_sp, uint64_t *new_sp, uint8_t *lock_to_release)
 * rdi = old_sp (pointer to current task's saved rsp field)
 * rsi = new_sp (new task's rsp value to restore)
 * rdx = lock_to_release (optional spinlock pointer to release after stack switch)
 *
 * Interrupt-state contract:
 *   The outgoing task's RFLAGS are pushed on its stack (pushfq) and the lock
 *   is released with a raw byte store, bypassing SpinlockGuard::drop. The
 *   saved RFLAGS therefore reflect the held lock (IF=0), not the state from
 *   before the lock was acquired. On resume, popfq restores those IF=0 flags.
 *   Callers that abandon the guard (schedule) must capture their pre-lock
 *   RFLAGS and restore them after switch_context returns. Brand-new task
 *   frames are built with an explicit RFLAGS word (e.g. 0x202, IF=1), which
 *   popfq loads on first entry.
 */
switch_context:
    // Push callee-saved registers
    pushfq
    pushq %rbx
    pushq %rbp
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15

    // Save old stack pointer
    movq %rsp, (%rdi)

    // Switch stack
    movq %rsi, %rsp

    // Release spinlock now that old task's stack frame is completely saved
    // and this CPU is officially executing on the new stack
    testq %rdx, %rdx
    jz 1f
    movb $0, (%rdx)

1:
    // Restore callee-saved registers from new stack
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbp
    popq %rbx
    popfq

    ret

.global task_trampoline
.type task_trampoline, @function
task_trampoline:
    popq %rdi       /* entry function pointer */
    popq %rsi       /* arg pointer */
    call task_entry_wrapper
2:  hlt
    jmp 2b

/*
 * enter_user_mode(entry_rip: u64, user_rsp: u64) -> !
 * Privilege transition from Ring 0 (Kernel) to Ring 3 (User) via iretq.
 * rdi = entry_rip (Canonical user virtual address of code)
 * rsi = user_rsp  (Canonical user virtual address of stack top)
 */
.global enter_user_mode
.type enter_user_mode, @function
enter_user_mode:
    cli

    /* Preserve IA32_FS_BASE across loading %fs selector (mov %ax, %fs zeroes FS.base) */
    movl $0xC0000100, %ecx
    rdmsr
    pushq %rdx
    pushq %rax

    /* Load user data segment selectors (GDT_USER_DS = 0x1B) */
    movw $0x1B, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %fs
    movw %ax, %gs

    /* Restore IA32_FS_BASE after loading %fs */
    popq %rax
    popq %rdx
    movl $0xC0000100, %ecx
    wrmsr

    /* Push iretq stack frame */
    pushq $0x1B          /* SS: User Data Segment (DPL 3) */
    pushq %rsi           /* RSP: User Stack Pointer */
    pushq $0x202         /* RFLAGS: Interrupts Enabled (IF=1, bit 1=1) */
    pushq $0x23          /* CS: User Code Segment (DPL 3) */
    pushq %rdi           /* RIP: User Instruction Pointer */

    /* Zero all general-purpose registers to eliminate kernel data leakage */
    xorq %rax, %rax
    xorq %rbx, %rbx
    xorq %rcx, %rcx
    xorq %rdx, %rdx
    xorq %rsi, %rsi
    xorq %rdi, %rdi
    xorq %rbp, %rbp
    xorq %r8,  %r8
    xorq %r9,  %r9
    xorq %r10, %r10
    xorq %r11, %r11
    xorq %r12, %r12
    xorq %r13, %r13
    xorq %r14, %r14
    xorq %r15, %r15

    iretq

/*
 * user_task_trampoline
 * Trampoline popped by switch_context when a new user-mode task begins.
 * Kernel stack contains:
 *   [sp+0]: user RIP (entry point)
 *   [sp+8]: user RSP (stack top)
 */
.global user_task_trampoline
.type user_task_trampoline, @function
user_task_trampoline:
    popq %rdi           /* user RIP */
    popq %rsi           /* user RSP */
    pushq %rsi          /* preserve user RSP across call */
    pushq %rdi          /* preserve user RIP across call */
    call prepare_user_entry
    popq %rdi           /* restore user RIP */
    popq %rsi           /* restore user RSP */
    call enter_user_mode
3:  hlt
    jmp 3b

/*
 * user_fork_trampoline
 * Entered via switch_context with the child's callee-saved registers already
 * loaded from its kernel-stack frame (rbx, rbp, r12-r15 hold the parent's
 * values at fork time). Kernel stack at entry:
 *   [rsp+0]: user RIP (post-syscall resume point)
 *   [rsp+8]: user RSP
 * Preserves the callee-saved set across prepare_user_entry, then enters
 * ring 3 via enter_user_mode_fork, which zeroes caller-saved registers and
 * RAX (the fork child sees a 0 return value).
 */
.global user_fork_trampoline
.type user_fork_trampoline, @function
user_fork_trampoline:
    popq %rdi           /* user RIP */
    popq %rsi           /* user RSP */
    pushq %rsi          /* preserve user RSP across call */
    pushq %rdi          /* preserve user RIP across call */
    pushq %rbx
    pushq %rbp
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    call prepare_user_entry
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbp
    popq %rbx
    popq %rdi           /* restore user RIP */
    popq %rsi           /* restore user RSP */
    jmp enter_user_mode_fork
4:  hlt
    jmp 4b

/*
 * enter_user_mode_fork(entry_rip=rdi, user_rsp=rsi) -> !
 * Like enter_user_mode, but preserves rbx/rbp/r12-r15 (fork child's
 * callee-saved state) instead of zeroing them. RAX is zeroed: the child
 * fork() returns 0. Remaining caller-saved registers are zeroed, which is
 * ABI-safe because they are dead on return from fork() in the caller.
 */
.global enter_user_mode_fork
.type enter_user_mode_fork, @function
enter_user_mode_fork:
    cli

    /* Preserve IA32_FS_BASE across loading %fs selector */
    movl $0xC0000100, %ecx
    rdmsr
    pushq %rdx
    pushq %rax

    movw $0x1B, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %fs
    movw %ax, %gs

    popq %rax
    popq %rdx
    movl $0xC0000100, %ecx
    wrmsr

    /* Push iretq frame (consumes %rdi/%rsi before they are zeroed) */
    pushq $0x1B          /* SS */
    pushq %rsi           /* RSP */
    pushq $0x202         /* RFLAGS */
    pushq $0x23          /* CS */
    pushq %rdi           /* RIP */

    xorq %rax, %rax      /* fork() returns 0 in the child */
    xorq %rcx, %rcx
    xorq %rdx, %rdx
    xorq %rsi, %rsi
    xorq %rdi, %rdi
    xorq %r8, %r8
    xorq %r9, %r9
    xorq %r10, %r10
    xorq %r11, %r11
    /* rbx, rbp, r12-r15 intentionally preserved */

    iretq

/*
 * user_clone_trampoline
 * Kernel stack at entry:
 *   [rsp+0]:  user RIP (post-syscall resume point)
 *   [rsp+8]:  user RSP (child stack)
 *   [rsp+16]: user R9  (musl __clone thread start function)
 */
.global user_clone_trampoline
.type user_clone_trampoline, @function
user_clone_trampoline:
    popq %rdi           /* user RIP */
    popq %rsi           /* user RSP */
    popq %r9            /* user R9 */
    pushq %r9           /* preserve user R9 across call */
    pushq %rsi          /* preserve user RSP across call */
    pushq %rdi          /* preserve user RIP across call */
    pushq %rbx
    pushq %rbp
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    call prepare_user_entry
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbp
    popq %rbx
    popq %rdi           /* restore user RIP */
    popq %rsi           /* restore user RSP */
    popq %r9            /* restore user R9 */
    jmp enter_user_mode_clone
5:  hlt
    jmp 5b

/*
 * enter_user_mode_clone(entry_rip=rdi, user_rsp=rsi, user_r9=r9) -> !
 */
.global enter_user_mode_clone
.type enter_user_mode_clone, @function
enter_user_mode_clone:
    cli

    /* Preserve IA32_FS_BASE across loading %fs selector */
    movl $0xC0000100, %ecx
    rdmsr
    pushq %rdx
    pushq %rax

    movw $0x1B, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %fs
    movw %ax, %gs

    popq %rax
    popq %rdx
    movl $0xC0000100, %ecx
    wrmsr

    pushq $0x1B          /* SS */
    pushq %rsi           /* RSP */
    pushq $0x202         /* RFLAGS */
    pushq $0x23          /* CS */
    pushq %rdi           /* RIP */

    xorq %rax, %rax      /* clone() returns 0 in the child */
    xorq %rcx, %rcx
    xorq %rdx, %rdx
    xorq %rsi, %rsi
    xorq %rdi, %rdi
    xorq %r8, %r8
    /* r9 intentionally preserved for musl __clone */
    xorq %r10, %r10
    xorq %r11, %r11
    /* rbx, rbp, r12-r15 intentionally preserved */

    iretq

