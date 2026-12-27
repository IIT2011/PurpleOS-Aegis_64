.code64
.section .text
.global syscall_entry_asm
.extern syscall_dispatch
.extern syscall_signal_hook

/*
 * Hardware SYSCALL entry:
 * Hardware saves:
 *   rcx = user rip
 *   r11 = user rflags
 * Hardware switches:
 *   cs = STAR[47:32]
 *   ss = STAR[47:32] + 8
 * Hardware clears IF via SFMASK.
 * Hardware DOES NOT switch %rsp!
 */
syscall_entry_asm:
    swapgs                      /* Swap user GS base with kernel per-CPU GS base */
    lfence                      /* Mitigate Spectre-SWAPGS (CVE-2019-1125) */
    movq %rsp, %gs:8            /* Save user %rsp in per-CPU bridge */
    movq %rcx, %gs:16           /* Save user %rip (fork resume point) */
    movq %rbx, %gs:32           /* Save user callee-saved registers (fork) */
    movq %rbp, %gs:40
    movq %r12, %gs:48
    movq %r13, %gs:56
    movq %r14, %gs:64
    movq %r15, %gs:72
    incq %gs:24                 /* Bump per-CPU syscall entry sequence */
    movq %gs:0, %rsp            /* Load dedicated kernel stack top from per-CPU kernel_rsp */
    /* Capture user CR3 for fork validation (push/pop on the kernel stack:
       the user stack is not guaranteed writable at rsp-8). */
    pushq %rax
    movq %cr3, %rax
    movq %rax, %gs:80
    popq %rax

    pushq %gs:8                 /* Push user RSP onto dedicated task kernel stack */
    swapgs                      /* Dispatch can schedule; keep GS consistent across kernel contexts. */
    pushq %r11                  /* Push saved user RFLAGS */
    pushq %rcx                  /* Push saved user RIP */

    pushq %rbp
    pushq %rbx
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15

    /* Preserve user argument and scratch registers across the Rust ABI call.
     * The user syscall ABI clobbers RAX, RCX, and R11 only. */
    pushq %rdi
    pushq %rsi
    pushq %rdx
    pushq %r8
    pushq %r9
    pushq %r10

    /* Call Rust syscall_dispatch(num, a1, a2, a3, a4, a5, a6) */
    /* Incoming: rax=num, rdi=a1, rsi=a2, rdx=a3, r10=a4, r8=a5, r9=a6 */
    /* System V AMD64 call convention: rdi, rsi, rdx, rcx, r8, r9, 7th arg on stack */
    pushq %r9                   /* 7th arg: a6 (maintains 16-byte stack alignment) */
    movq %r8, %r9               /* 6th arg: a5 */
    movq %r10, %r8              /* 5th arg: a4 */
    movq %rdx, %rcx             /* 4th arg: a3 */
    movq %rsi, %rdx             /* 3rd arg: a2 */
    movq %rdi, %rsi             /* 2nd arg: a1 */
    movq %rax, %rdi             /* 1st arg: num */

    call syscall_dispatch

    addq $8, %rsp               /* Clean up 7th arg on stack */

    /* Ring-3 signal delivery / rt_sigreturn hook:
     * rdi = syscall return value (rax), rsi = pointer to saved SyscallFrame (%rsp).
     * Returns final rax to deliver to Ring 3. */
    movq %rax, %rdi
    movq %rsp, %rsi
    call syscall_signal_hook

    /* Sanitize saved user RFLAGS at 104(%rsp): enforce IF=1, clear IOPL/RF/VM/AC */
    movq 104(%rsp), %r11
    andq $~0x00073000, %r11
    orq  $0x00000202, %r11
    movq %r11, 104(%rsp)

    /* Canonical lower-half user RIP check (defeats Intel SYSRET #GP CVE-2012-0217) */
    movq 96(%rsp), %rcx
    shrq $47, %rcx
    testq %rcx, %rcx
    jz .Lsysret_canonical_ok
    movq $0, 96(%rsp)
.Lsysret_canonical_ok:
    lfence                      /* Speculation barrier before returning to Ring 3 */

    popq %r10
    popq %r9
    popq %r8
    popq %rdx
    popq %rsi
    popq %rdi

    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbx
    popq %rbp

    popq %rcx                   /* Restore user RIP */
    popq %r11                   /* Restore user RFLAGS */
    popq %rsp                   /* Restore user RSP directly from task's private kernel stack */

    sysretq
