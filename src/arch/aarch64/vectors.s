.section .text
.global aarch64_vectors
.balign 2048
aarch64_vectors:
.macro ventry label
    b \label
    .balign 128
.endm
    ventry sync_stub
    ventry irq_stub
    ventry fiq_stub
    ventry serr_stub
    ventry sync_stub
    ventry irq_stub
    ventry fiq_stub
    ventry serr_stub
    ventry sync_stub
    ventry irq_stub
    ventry fiq_stub
    ventry serr_stub
    ventry sync_stub
    ventry irq_stub
    ventry fiq_stub
    ventry serr_stub

.macro save_regs
    sub sp, sp, #160
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x30, [sp, #144]
.endm

.macro restore_regs
    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldp x18, x30, [sp, #144]
    add sp, sp, #160
.endm

sync_stub:
    save_regs
    bl aarch64_sync_handler
    restore_regs
    eret

irq_stub:
    save_regs
    bl aarch64_irq_handler
    restore_regs
    eret

fiq_stub:
    b serr_stub

serr_stub:
    b serr_stub
