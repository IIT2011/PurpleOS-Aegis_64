# ARM64 SMP + Scheduler Implementation Plan

**Status:** audit + implementation plan (documentation only).
**Audit date:** 2026-12-23.
**Scope:** `src/arch/aarch64/{smp,sched,gic,timer,vectors}.rs` and the
supporting ARM64 boot/memory/MMU paths, compared against the x86_64
reference (`Aegisx64` / `AegisSchedx64`: `src/kernel/{smp,task}.rs`,
`src/arch/x86_64/`, `src/sync/`).

**This document does not claim any runtime verification.** No build, no
QEMU run and no hardware test was performed for this audit; every
"acceptance test" below is a proposal. No code was changed: another
subagent is concurrently porting `src/`, so findings are against the
working-tree snapshot described in §1 and file/line positions may move.

> **Path note:** the scheduler design document lives at repository root
> `SCHEDULER_DESIGN.md`, not `docs/SCHEDULER_DESIGN.md` (there is no copy
> under `docs/`). The root file is referenced throughout.

---

## 1. Sources read and snapshot

| Area | Files |
|---|---|
| ARM64 SMP / scheduler | `src/arch/aarch64/smp.rs` (156 L), `sched.rs` (245 L), `gic.rs` (50 L), `timer.rs` (28 L), `vectors.rs` (46 L), `vectors.s` (70 L), `mod.rs` (86 L) |
| ARM64 boot / memory / MMU | `src/main.rs` (aarch64 path), `src/arch/aarch64/{dtb,memory,vmm,serial,linker.ld}`, `aarch64-aegis64.json` |
| x86_64 reference | `src/kernel/{smp,task,topology_sched,cpu_power,irq,syscall}.rs`, `src/arch/x86_64/{cpu,idt,gdt}.rs`, `src/drivers/{apic,pit}.rs`, `src/kernel/switch.s`, `src/boot.s` |
| Synchronisation | `src/sync/{spinlock,rcu}.rs`, `src/arch/mod.rs` (`hal_irq`) |
| Design docs | root `SCHEDULER_DESIGN.md`, `docs/DRIVER_ABI.md`, `AGENTS.md`, `STATUS.md`, `AI_RESUME_AEGISFS_V4.md`, `docs/ARM64_PORTING_ARCHITECTURE.md` |

Working tree note: `src/arch/aarch64/{sched,vectors,memory,vmm}.rs`,
`src/kernel/mod.rs` and `src/main.rs` have uncommitted edits from the
concurrent port. This plan treats the files as read, not as final.

Documentation drift already visible: `docs/ARM64_PORTING_ARCHITECTURE.md`
still says "not yet bootable", `STATUS.md` says ARM64 boots with 4-core SMP
and the scheduler, and `SCHEDULER_DESIGN.md` states 64 KiB task stacks and
1/2/5/10-tick priority slices while `src/kernel/task.rs` uses 64 pages
(256 KiB) and 20/10/5/1 ticks. Updating these docs is work item **P2-7**.

---

## 2. Executive summary

The ARM64 code is honest early bring-up, not yet an SMP scheduler:

1. **SMP is "secondaries online and parked."** PSCI `CPU_ON` starts cores,
   each gets a GIC CPU interface and then sits in `wfi` with interrupts
   masked. No secondary ever runs a task or touches the runqueue.
2. **The scheduler is a uniprocessor demo with IRQ preemption.** It has one
   global `Sched` (8 tasks, one `current`), no priority, no sleep/block/exit,
   no per-CPU state, and it saves/restores `ELR_EL1`/`SPSR_EL1` by hand across
   switches. That bookkeeping is the documented suspect for the open
   A:B ≈ 1:50 fairness bug (`STATUS.md`).
3. **The most dangerous defects are in the SMP entry contract, not the
   round-robin loop:** secondaries run Rust with the MMU and caches off while
   the boot core has them on; `VBAR_EL1` is never set on secondaries; PSCI
   targets are truncated to `Aff0`; the secondary-stack indexing has an
   off-by-one for the 8th CPU; and any IRQ taken on a secondary can call the
   global `yield_now()` and run a boot-core task twice.
4. **The right direction already exists in places:** EOI-before-preemption
   in the IRQ path is correct, the DAIF token in `Spinlock` is the right
   primitive, PSCI conduit selection from the DTB is correct, each secondary
   does initialise its own GIC CPU interface, and FP/SIMD is enabled before
   Rust.

**Recommended strategy:** first make secondary CPUs architecturally safe
(MMU, per-CPU state, vectors, full MPIDR), then replace the ELR/SPSR
bookkeeping with a hardware-style exception frame on the task stack and
switch only `SP`, then add SGI-based rescheduling, and only afterwards add
the richer task model. The long-term goal should be one scheduler core
shared by both architectures with an arch context-switch backend, not two
diverging schedulers.

---

## 3. Comparison: x86_64 reference vs ARM64 current vs required

Legend: **x64** = working principle in `Aegisx64`/`AegisSchedx64`;
**ARM64 now** = `AegisARM64`/`AegisSchedARM64` as read;
**Required** = target behaviour for the ARM64 port. References are to the
audit snapshot.

| Area | x64 mechanism | ARM64 now | Required |
|---|---|---|---|
| **Per-CPU data** | APIC ID → logical CPU map (`smp.rs`), `SchedState.current[MAX_CPUS]` (`task.rs`), per-CPU TSS entries + IST/default stacks in a shared GDT (`gdt.rs`), per-CPU syscall block via `MSR_KERNEL_GS_BASE` (`syscall.rs`), `CURRENT_VECTOR[8]` (`irq.rs`) | None. MPIDR is read once during bring-up (`smp.rs`); one global `Sched.current` (`sched.rs`); globals in `gic.rs`/`timer.rs`; `ONLINE` starts at 0 and excludes the BSP (`smp.rs`) | `PerCpu` block per core in `TPIDR_EL1` (cpu index, MPIDR, current/idle task, preempt/IRQ nesting, pending resched, timer state, runqueue, exception stack top), MPIDR→index map from DTB, BSP = CPU 0. Hot paths read `TPIDR_EL1`, never MPIDR/DTB |
| **Spinlocks / IRQ masking** | `cli`/`sti` with RFLAGS token; `Spinlock` masks IRQs; `switch_context` raw-releases the lock *after* the stack swap; EOI after handler | DAIF token, but only IRQ (`I`) is masked (`daifset #2`); FIQ stays enabled while its vector stub spins forever; scheduler drops the guard (unlocks) *before* `arm64_switch_to`, so the outgoing task is already `READY` in a global table; no WFE/ticket queue, no lockdep, no preempt count | Full DAIF token (at least `I`+`F`), lock handoff across the stack switch (release after SP swap) or per-CPU locks, WFE-based queued/ticket lock, lock-order validation, `preempt_count`, documented lock order |
| **IPIs / SGIs** | LAPIC ICR; vectors `0xFD` resched / `0xFE` halt; broadcast all-except-self; handlers registered in IDT; `broadcast_resched()` on spawn/kill/wake, `broadcast_halt()` on panic | None. Only PPI 30 is enabled (`gic.rs`); no SGI allocation, send, handler or broadcast; secondaries are parked and never rescheduled | SGI allocator (e.g. SGI 0 = resched, 1 = halt/stop, 2 = TLB shootdown), `gic::send_sgi(target, sgi)`, dispatch in the IRQ handler, broadcast helpers; used by spawn/wake/kill/migration and TLB invalidation |
| **CPU hotplug / PSCI states** | ACPI MADT enumeration; INIT-SIPI-SIPI trampoline at `0x8000`; per-AP GDT/IDT/syscall/APIC/scheduler-idle init; halt IPI parks cores; HWP power policy; no true offline | DTB `/cpus` + PSCI conduit; `CPU_ON` only; target truncated to `Aff0` (`target & 0xff`); entry passed as a virtual address; secondary starts MMU-off, `VBAR` unset, timer off, `DAIF` masked, then parks; no PSCI version/capability check; no `CPU_OFF`/`CPU_SUSPEND`/`AFFINITY_INFO`/`MIGRATE`; `SYSTEM_OFF`/`RESET` constants unused; no idle states; secondary stack index `(Aff0+1)` overflows for CPU 7 | PSCI discovery (`VERSION`, `FEATURES`), full MPIDR (`Aff3:Aff2:Aff1:Aff0`) target, physical entry point, secondary enables MMU/caches/VBAR/per-CPU/GIC/timer/FP before Rust, `CPU_OFF` for hot-unplug, `CPU_SUSPEND` for idle, `AFFINITY_INFO`, `MIGRATE` if needed, `SYSTEM_OFF`/`RESET` wired to power; online count includes BSP |
| **Scheduler runqueue** | Shared `[Task; 32]` + `current[8]`; states Unused/Ready/Running/Sleeping/Blocked/Stopped/Terminated; priority, affinity, `last_cpu`, time slice, sleep deadline; per-CPU `pick_next` scans the shared table honouring affinity, priority and cache affinity; spawn/kill/wake broadcast resched; idle task per CPU | One global `Sched` with 8 tasks and one `current`; states FREE/READY/RUNNING only; no priority/affinity/sleep/block/stop/terminate/exit; static stacks; entry takes no argument; spawn does not kick the target CPU | Parity task model: full state machine, per-CPU `current`, priority + slice, affinity, sleep/wake, exit/reap, argument passing, per-CPU idle task, SGI wakeups; then per-CPU runqueues + stealing |
| **Preemption points** | Per-CPU timer tick decrements the running task's slice; `schedule()` at slice expiry; BSP is the global timekeeper; resched IPI; explicit yield/sleep; deferred `force_exit` only at the syscall boundary; `schedule()` refuses to switch a force-exit task mid-syscall | Every 10th timer IRQ calls `yield_now()` directly inside the IRQ handler; no per-task slice; one global `PREEMPT_TICKS`; `preempt()` runs on *any* CPU that takes an IRQ; no resched flag/IPI; no `preempt_count`; no force-exit/syscall-boundary concept | Set `needs_resched` in the IRQ, take it at a safe point (IRQ exit / `schedule()`), per-task slice, `preempt_count`, per-CPU timer but a single global tick owner, SGI kick; never context-switch from an arbitrary IRQ without per-CPU state |
| **Load balancing** | Placement at spawn through `topology_sched::select_best_cpu` (affinity, LLC, P/E core, policy, load); pick prefers `last_cpu` then affinity; no active work stealing; tasks can migrate when re-picked | None; one queue; secondaries never run tasks | Stage 1: affinity + per-CPU `current` + placement parity. Stage 2: periodic push/pull migration or work stealing, per-CPU load accounting, never migrate a running/blocked task |
| **Idle** | One idle task per CPU (BSP id 2, AP `idle-N`), priority Idle, `hlt` loop; AP timer masked | No idle task; `run()` halts the boot core if nothing else is ready; secondaries park in `wfi` with `DAIF` masked and no wake event | Per-CPU idle task in the runqueue; `wfi` with IRQs enabled and a re-check of pending work under lock (no lost wakeup); shallow PSCI `CPU_SUSPEND`; tickless idle later |
| **Priority / fairness** | 4 priority tiers, slices 20/10/5/1 ticks (code), round-robin within a tier; `SCHEDULER_DESIGN.md` says 1/2/5/10 ticks (doc drift); no aging | Pure round-robin, fixed 10-IRQ quantum, no priority; known unfair slices A:B ≈ 1:50 (`STATUS.md`) | Fix the switch model first (frame on stack), then priority + slice parity, measure fairness, add aging/EEVDF, keep idle lowest |
| **Context switch** | `switch.s`: saves RFLAGS + rbx/rbp/r12–r15 + RSP, raw-releases the lock after the stack swap, `popfq` restores the target's flags; trampoline calls entry then exits; user/fork trampolines; FXSAVE/FXRSTOR for user SIMD; CR3, FS base and TSS `rsp0` updated by `schedule()` | `arm64_switch_to` saves x19–x28, x29, x30 and SP (96 B); no DAIF, no FP/SIMD, no `TPIDR_EL0`, no `TTBR0`/ASID; trampoline only clears IRQ mask; no exit path; `ELR_EL1`/`SPSR_EL1` copied into the task struct and rewritten after resume; lock dropped before the switch | Save a full exception frame (x0–x30, `ELR_EL1`, `SPSR_EL1`, DAIF, FPCR/FPSR, q0–q31 when FP is owned) on the task stack at entry; switch only SP; resume with `eret` from the frame; keep lock handoff; later `TPIDR_EL0`/`TTBR0`/ASID; exit path |
| **Stack guards** | Boot stack has a reserved guard slot (`boot.s`), IST1 double-fault stack, per-CPU default stacks; task stacks come from the PMM (no guard page) at 256 KiB | Static `.bss` task stacks 8 × 16 KiB with no guard; secondary stacks 8 × 16 KiB with an off-by-one at the last CPU; no exception/IST stacks; 16 KiB is small for deep call chains | PMM-backed task stacks with an unmapped guard page below, size parity (≥64 KiB, target 256 KiB for deep FS chains), per-CPU exception stack, double-fault/SError stack, canary + watermark, compile-time bounds assert |

### 3.1 Additional rows that matter for SMP correctness

| Area | x64 mechanism | ARM64 now | Required |
|---|---|---|---|
| **Exception vectors** | 256-entry IDT, IST for double fault, user faults terminate the task, kernel faults panic with kdump + halt IPI | One 16-entry table; `VBAR_EL1` set only on BSP; lower-EL entries reuse the kernel stub (no `SP_EL1` switch); sync handler halts forever; FIQ/SError spin; no nesting/priority; no fault decode | All 16 entries, per-CPU `VBAR`, lower-EL stubs switch to `SP_EL1`/per-CPU exception stack, full frame save, FIQ/SError handlers, fault dispatch, nesting policy, user-fault kill path |
| **Timer / timekeeping** | PIT/LAPIC 100 Hz; only CPU 0 advances the global tick; per-CPU LAPIC timer masked on APs; per-task CPU ticks | `CNTP` initialised on BSP only; global `TICKS` would be incremented by any CPU that takes the IRQ (double count if secondaries get timers); `TVAL` reload drifts; no `CVAL` | Per-CPU timer for preemption, one global tick owner (BSP), `CNTP_CVAL` deadline programming, no double count, per-CPU deadline bookkeeping |
| **FP/SIMD state** | `fxsave64`/`fxrstor64` around user task switches | Enabled at boot (`CPACR_EL1`), but never saved/restored across tasks | Save/restore q0–q31 + FPCR/FPSR per task (or build the kernel general-regs-only and save only user FP state) |
| **MMU / ASID / TLB** | CR3 switch per task, `invlpg` for local changes | MMU enabled on BSP only; secondaries execute with MMU/caches off; one shared root; no ASID; no TLB shootdown | MMU on every core before shared atomics; per-task `TTBR0` + ASID; `tlbi` local + SGI shootdown for cross-CPU invalidations |
| **Panic / halt** | Broadcast halt IPI, print CPU/panic frame, kdump ring | Panic halts only the local core; secondaries keep running/parked; no kdump | Halt/stop SGI, kdump record, owner CPU printed, serialised panic output |

---

## 4. Detailed gap analysis

### 4.1 Per-CPU data (P0)

x86 has a real per-CPU story: a logical CPU id derived from the APIC id,
per-CPU scheduler `current`, per-CPU TSS/GDT/IST stacks and a GS-based
syscall block. ARM64 has none of it. `smp.rs` reads `MPIDR_EL1` during
bring-up and throws it away; the scheduler has a single global `current`;
`gic.rs`, `timer.rs` and `sched.rs` all use globals. `ONLINE` also starts at
zero, so `online_count()` means "secondary cores", not "online CPUs"
(x86 starts at 1 for the BSP).

This is the root enabler for almost every other bug: without knowing which
CPU is executing, the IRQ path cannot decide whether it may switch, the
timer cannot attribute ticks, and the GIC cannot target an IPI.

**Required:** a `PerCpu` block installed in `TPIDR_EL1` (the AArch64
equivalent of the x86 GS block), an MPIDR→index map built from the DTB, and
a `current_cpu()` fast path that never parses the DTB or reads MPIDR.

### 4.2 Spinlocks and interrupt state (P0)

The `Spinlock` already saves/restores `DAIF`, which is the correct shape.
But `read_and_disable_interrupts` only masks IRQ (`daifset #2`), leaving
FIQ enabled in the token while the FIQ vector is an infinite branch. FIQ is
never unmasked today (boot only clears the I bit), so this is latent
rather than active, but any future `daifclr #0` (or firmware state) would
expose it: a critical section could take a FIQ it cannot handle. On ARM64
an IRQ exception already masks D/A/I/F, so the common nesting case is safe.

Worse for the scheduler: `yield_now()` locks `SCHED`, marks the outgoing
task `READY`, copies `sp`, and then **drops the guard before
`arm64_switch_to`**. The lock is free while the outgoing task's register
state has not been saved yet. On x86 the lock is released *inside* the
assembly after the stack swap, precisely to close this window. Today it is
"safe" only because exactly one CPU runs the scheduler.

**Required:** hand the raw lock to the switch routine (release after the
SP swap), or make runqueues per-CPU; a `preempt_count`; lock-order
checking; and a WFE-backed queued lock for contention.

### 4.3 IPIs / SGIs (P0)

`kernel/smp.rs` has `broadcast_resched()`/`broadcast_halt()` over LAPIC
IPIs and IDT handlers. ARM64 has no equivalent: `gic.rs` enables only PPI
30, and the IRQ handler only special-cases INTID 30. There is no SGI send,
no SGI handler and no reschedule kick. Spawned ARM64 tasks only ever start
because the timer happens to preempt.

**Required:** allocate SGIs (0–15 are per-CPU and banked), implement send
for GICv2 (`GICD_SGIR`) and later GICv3 (`ICC_SGI1R_EL1`), dispatch in the
IRQ handler, and use them for resched, halt/stop, TLB shootdown and future
work stealing.

### 4.4 CPU bring-up, hotplug and PSCI (P0)

Current bring-up (`smp.rs`):

- `PSCI_CPU_ON` target is `target & 0xff` (Aff0 only). On a multi-cluster
  or multi-threaded system this can start the wrong core or fail. The BSP
  comparison uses a different mask (`& 0x00ff_ffff`), so the two paths do
  not even agree on identity.
- The entry point is `arm64_secondary_entry as usize as u64`. It happens to
  be a physical address only because the kernel identity-maps RAM. PSCI
  requires the physical address; this must be explicit, not accidental.
- The secondary runs with the MMU and caches off (PSCI reset state) while
  the BSP has both on. It executes Rust, takes spinlocks, does atomics and
  prints to the UART in that state. On real hardware this mixes cacheable
  and non-cacheable views of the same memory (lost atomicity, stale data);
  LL/SC atomics are not architecturally guaranteed on non-cacheable memory.
- It never sets `VBAR_EL1`, `TPIDR_EL1`, the timer or DAIF. It parks in
  `wfi` with interrupts masked, so it is dead weight.
- Stack index `(Aff0 + 1) * 16 KiB` with an 8-stack array overflows when
  Aff0 = 7 (the 8th CPU), and `MAX_SECONDARIES` is unused.
- No `PSCI_VERSION`/`FEATURES` check, no return-code handling beyond
  logging, no wait for the core to actually come online.
- No hotplug: `CPU_OFF`, `CPU_SUSPEND`, `AFFINITY_INFO`, `MIGRATE` are
  absent; `SYSTEM_OFF`/`SYSTEM_RESET` constants are unused. x86 has no true
  hotplug either, but it does have ACPI enumeration, per-AP init and a halt
  IPI.

**Required:** a small `psci` layer with version/capability discovery and
validated calls; full MPIDR targets; a secondary entry that enables the
MMU and per-CPU state before any Rust; `CPU_OFF`/`SUSPEND`/`AFFINITY_INFO`
for hotplug and idle; and `SYSTEM_OFF`/`RESET` wired into the power paths.

### 4.5 Scheduler core and runqueue (P0/P1)

`AegisSchedARM64` (`sched.rs`) is a bounded 8-slot round-robin:

- one global `current`; global `PREEMPT_TICKS`;
- states `FREE/READY/RUNNING` only; no sleeping, blocked, stopped,
  terminated or zombie state;
- no priority, affinity, time slice, CPU accounting or last-CPU;
- no task exit/reap: entries must never return, stacks are never freed;
- spawn takes no argument, and does not kick another CPU;
- static 16 KiB stacks in `.bss`.

`AegisSchedx64` (`task.rs`) has a 32-slot shared table with per-CPU
`current`, the full state machine, four priorities with slices, affinity,
sleep deadlines, exit/zombie/reap, stack allocation from PMM, per-task
native/POSIX metadata, SIMD save for user tasks, and a placement policy.

**Required:** port the task model, not just the switch. Keep the shared
table + per-CPU `current` as stage 1 (matching x86), then move to per-CPU
runqueues + stealing as stage 2.

### 4.6 Preemption (P0)

The IRQ path does EOI before `preempt()`, which is correct and should be
kept. But `preempt()` then calls `yield_now()` directly inside the IRQ
handler, with:

- a fixed 10-IRQ quantum, not the task's slice;
- one global counter shared by all CPUs;
- no check that this CPU owns the scheduler state;
- no `preempt_count` or "defer to IRQ exit" flag;
- manual `ELR_EL1`/`SPSR_EL1` save/restore, which mixes cooperative and
  IRQ switch-out contexts. `ELR_EL1` is meaningless when `yield_now()` is
  called from ordinary task context (it is stale from the last exception),
  yet it is stored into the task record and later written back on resume.

That last point is the class of bug the project documents as the suspect
for the open A:B ≈ 1:50 unfairness (`STATUS.md`: "ELR/SPSR bookkeeping
across IRQ switches"): the scheduler stores return state in a side table
keyed by a global `current` instead of on the stack where the interrupted
context actually lives. The x86 design does not need this bookkeeping because the
interrupted RIP/RFLAGS are already in the hardware frame on the kernel
stack; `switch_context` only swaps `rsp`, and the eventual `iretq` uses the
frame.

**Required:** save `ELR_EL1`/`SPSR_EL1` into the IRQ stack frame (as x86
hardware does), switch only SP, and resume with `eret` from the frame.
Cooperative yield then needs no ELR/SPSR games at all. Add a per-task
slice and a `needs_resched` flag consumed at the IRQ exit or in
`schedule()`.

### 4.7 Load balancing and topology (P1)

x86 places new tasks with `topology_sched::select_best_cpu` using affinity,
LLC, P/E core kind, policy and per-CPU load; `pick_next` prefers `last_cpu`
and honours affinity. The topology probe is CPUID-based and therefore
x86-only. ARM64 has no placement, no affinity and no migration.

**Required:** parse MPIDR affinity (and optional DTB `cpu-map`) into
package/core/thread topology, make `topology_sched` arch-neutral with an
ARM64 probe backend, and add affinity + placement parity. Active balancing
(push/pull or stealing) is stage 2.

### 4.7.1 Idle (P1)

x86 has an idle task per CPU and a `hlt` loop. ARM64 has no idle task; if
nothing is ready, `run()` halts the boot core, and secondaries park in
`wfi` with no wake event. **Required:** per-CPU idle tasks, `wfi` with IRQs
enabled and a work re-check under lock, plus optional PSCI idle states.

### 4.8 Priority and fairness (P1)

x86 has four priority tiers with per-tier slices and round-robin within a
tier. ARM64 is pure round-robin with a fixed quantum and the open
unfairness bug. **Required:** first remove the context-switch defect
(§4.6), then add priority/slice parity and measure. Without a measurement
test, "fair" cannot be claimed.

### 4.9 Context switch (P0)

`arm64_switch_to` saves x19–x28, x29, x30 and SP. Missing:

- FP/SIMD (q0–q31, FPCR/FPSR) — the kernel is compiled with FP enabled and
  LLVM emits NEON for bulk operations, so two tasks can silently corrupt
  each other's vector state;
- DAIF (the target's interrupt state is not restored by the switch; each
  task's own local `flags` happens to do it after resume);
- `TPIDR_EL0` (TLS), `TTBR0_EL1`/ASID (user address spaces, later);
- an exit path for tasks that return.

The x86 switch also raw-releases the scheduler lock after the stack swap;
the ARM64 switch drops it before. See §4.2.

**Required:** keep the switch minimal (SP + callee-saved) but pair it with
a full entry frame that owns ELR/SPSR/DAIF/FP, and move address-space/TLS/
stack-top updates into `schedule()` as x86 does (`CR3`, FS base, TSS rsp0 →
`TTBR0`, `TPIDR_EL0`, `SP_EL1`).

### 4.10 Stack guards and stacks (P0/P1)

x86's boot stack has a reserved guard region and the double-fault path has
IST1; task stacks are 256 KiB from the PMM. ARM64 stacks are adjacent
16 KiB arrays in `.bss`, with no guard, no exception stack, no watermark
and an off-by-one in the secondary array. A single deep call chain silently
corrupts the next task's context.

**Required:** PMM-backed stacks, an unmapped guard page below each, a
per-CPU exception stack, canaries/watermarks, and a size decision driven by
the deepest kernel call chain (AegisFS debug builds exceeded 128 KiB on
x86, hence 256 KiB).

### 4.11 GIC and vectors (P0)

The GIC code is GICv2-only, enables only PPI 30, and does not program
priorities/grouping beyond `PMR=0xF0`. The vector table is a single table
set on the BSP; the IRQ stub does not save `ELR_EL1`/`SPSR_EL1`, and the
lower-EL entries do not switch to `SP_EL1` (once user mode exists, an
exception from EL0 would push the frame onto the user stack). The sync
handler prints and halts on every fault; FIQ and SError spin.

**Required:** per-CPU `VBAR_EL1` setup, a proper frame, lower-EL vs
current-EL stubs, fault classification (data abort with ESR/FAR, user vs
kernel), FIQ/SError handling, and an IRQ registration layer that the
kernel IRQ framework (`kernel/irq.rs`) can use through an arch backend.
`docs/DRIVER_ABI.md` documents the IRQ/MSI imports (`irq_alloc_msi`,
`irq_register`, …); those are x86-APIC-specific today and will need an ARM64
GIC backend before APDRV drivers can request interrupts on ARM64.

---

## 5. Prioritized work items

Priorities: **P0** = correctness/safety blockers before claiming SMP or
preemptive scheduling; **P1** = parity with the x86 working principles;
**P2** = scalability, policy, observability and convergence.

Every acceptance test below is **proposed and not executed**.

### P0-1: Secondary CPU entry contract (MMU, VBAR, per-CPU, PSCI)

**Files:** `src/arch/aarch64/smp.rs`, `dtb.rs`, `vectors.rs`, new
`psci.rs`, new `percpu.rs`, `linker.ld` (stack section), `main.rs` (init
order).

**Work:**
1. Build the PSCI target from the full MPIDR (`Aff3:Aff2:Aff1:Aff0`), not
   `& 0xff`; use the same identity helper for the BSP-skip check.
2. Query `PSCI_VERSION`/`PSCI_FEATURES`; handle `-4 already on` and
   `-5 on pending`; do not start the BSP.
3. Pass the physical entry address explicitly (identity map makes it
   equal today; assert it).
4. Secondary assembly: bounds-checked stack from the MPIDR map, then
   `TTBR0_EL1`/`TCR_EL1`/`MAIR_EL1`/`SCTLR_EL1` (MMU + caches), `VBAR_EL1`,
   `TPIDR_EL1`, `CPACR_EL1`, per-CPU GIC interface, per-CPU timer, `DAIF`
   unmask, then Rust → idle.
5. Boot CPU waits (bounded) for each secondary to report online before
   using it.
6. Compile-time assert `MAX_CPUS <= SECONDARY_STACKS`.

**Acceptance (proposed):**
- 4-vCPU QEMU: each core logs a distinct MPIDR and CPU index; each reads
  `SCTLR_EL1.M == 1`, nonzero `VBAR_EL1`, unique `TPIDR_EL1`; a per-CPU
  counter increments on all four for 60 s with no exception.
- 8-vCPU DTB: all stacks have intact canaries (no overlap).
- Synthetic multi-cluster DTB: `CPU_ON` target contains the full MPIDR
  (logged), and no call is made for the BSP.
- Negative: PSCI returns an error → boot continues uniprocessor with a
  clear log, no hang.

### P0-2: Eliminate cross-CPU task aliasing

**Files:** `src/arch/aarch64/sched.rs`, `vectors.rs`, `smp.rs`.

**Work:** until per-CPU scheduler state exists, hard-gate `preempt()` and
`yield_now()` to the CPU that owns `SCHED.current` (BSP), or better,
introduce per-CPU `current` in the same change. Add a debug ownership field
(`running_cpu`) with CAS on switch-in.

**Acceptance (proposed):** with timer IRQs enabled on all cores and an SGI
storm, the invariant "a task is Running on at most one CPU" holds (assert
fires zero times) for 10 minutes; no counter is ever incremented twice by
the same task concurrently.

### P0-3: Frame-based context switch (remove ELR/SPSR bookkeeping)

**Files:** `src/arch/aarch64/vectors.s`, `vectors.rs`, `sched.rs`.

**Work:** in the IRQ/sync stubs, save x0–x30, `ELR_EL1`, `SPSR_EL1` and
DAIF into a fixed frame on the task stack; the scheduler switches only SP;
resume restores the frame and `eret`s. Delete `Task.elr`/`Task.spsr` and
every `mrs/msr elr_el1` in `sched.rs`. Cooperative yield uses the same
switch (it simply returns on the caller's stack).

**Acceptance (proposed):**
- Two equal-priority CPU-bound tasks: slice ratio 50 % ± 2 % over 10 000
  timer ticks, switch count within ±5 % of expected.
- Alternating cooperative yield / IRQ preemption: both tasks make progress
  within 10 %, no task ever resumes at the wrong PC.
- Static gate: no `ELR_EL1`/`SPSR_EL1` access in `sched.rs`.

### P0-4: FP/SIMD ownership

**Files:** `sched.rs`, `vectors.s`, `mod.rs` (CPACR policy).

**Work:** either build the kernel with general-registers-only and save FP
only for user tasks, or save/restore q0–q31 + `FPCR`/`FPSR` per task on
every switch. Lazy FP (CPACR trap + per-CPU owner) is a later optimisation.

**Acceptance (proposed):** two tasks fill all 32 vector registers with
distinct patterns, yield/preempt 1 000 times, and verify every register
after each resume; a third IRQ-context check verifies FP state across a
preemption.

### P0-5: Complete exception entry and vector table

**Files:** `src/arch/aarch64/vectors.s`, `vectors.rs`.

**Work:** distinct stubs for the four exception classes × four origins;
lower-EL entries set `SP_EL1` (per-CPU exception stack); save the full
frame; `sync` dispatch by ESR (data abort, instruction abort, SVC, BRK,
unknown), with user faults killing the task and kernel faults panicking
with a kdump record; FIQ/SError handlers; nesting policy (nested IRQ only
after a documented point); per-CPU `VBAR` on every core.

**Acceptance (proposed):** fault-injection task dereferences a bad pointer
from EL0/EL1 → decoded ESR/FAR log, user task killed or kernel panic as
appropriate, system continues/halts deterministically; FIQ injection is
handled, not spun.

### P0-6: GIC/IPI foundation

**Files:** `gic.rs`, `vectors.rs`, new `ipi.rs`, `timer.rs`.

**Work:** per-CPU interface init on every core; enable PPI 30 per CPU;
SGI allocation and send (GICv2 `GICD_SGIR`, later GICv3 `ICC_SGI1R_EL1`);
SGI dispatch by INTID; resched/halt/stop/TLB SGIs; EOI ordering preserved
(EOI before any reschedule); spurious INTID handling.

**Acceptance (proposed):** CPU 0 sends SGI 0 to each CPU in turn; each
target records receipt exactly once; broadcast excludes self; a spurious
INTID does not switch tasks.

### P0-7: Lock and IRQ-state discipline

**Files:** `src/sync/spinlock.rs`, `sched.rs`, `arch/aarch64/mod.rs`.

**Work:** DAIF token that masks at least I+F; `preempt_count`; WFE
backoff; optional queued/ticket lock; lockdep with class ordering
(`SCHED` > per-CPU runqueue > `SERIAL` > GIC); raw lock handoff across the
context switch; document that no lock may be held across a switch unless
handed off.

**Acceptance (proposed):** lockdep enabled, run scheduler + console +
spawn stress on 4 CPUs for 10 minutes with no report and no lockup; a
deliberately inverted test lock pair is caught by lockdep.

### P1-1: Task model parity

**Files:** `sched.rs` (or converge with `src/kernel/task.rs`), `main.rs`.

States, priorities and slices, affinity, sleep/wake, blocked/stopped,
exit/zombie/reap, entry argument, per-CPU `current`, per-CPU idle task,
MAX_TASKS parity or a documented bound. **Acceptance (proposed):**
lifecycle test (spawn → run → sleep → wake → stop → resume → exit → reap)
leak-free over 10 000 cycles; affinity test; no slot leak.

### P1-2: Per-CPU timer and timekeeping

**Files:** `timer.rs`, `vectors.rs`, `sched.rs`.

Initialise `CNTP` on every core; program `CNTP_CVAL_EL0` deadlines; only
the BSP advances the global tick; per-CPU preemption accounting; handle
spurious timer interrupts. **Acceptance (proposed):** tick rate stays
100 Hz ± 1 % with 1, 2 and 4 CPUs (no N× speedup); no lost timer interrupt
under load.

### P1-3: Resched/halt SGI integration

**Files:** `smp.rs`, `ipi.rs`, `sched.rs`, panic path.

`broadcast_resched()` on spawn/wake/kill/migration; halt/stop on panic;
kdump record. **Acceptance (proposed):** a task spawned on the BSP starts
on the least-loaded CPU within one tick; panic on one CPU stops all others.

### P1-4: Topology, affinity and load balancing

**Files:** `src/kernel/topology_sched.rs` (make arch-neutral), new
`src/arch/aarch64/topology.rs`, `dtb.rs` (optional `cpu-map`), `task.rs`.

MPIDR affinity → package/core/thread; DTB `cpu-map` when present;
`select_best_cpu` backend parity; affinity enforcement; stage 2 push/pull
or stealing. **Acceptance (proposed):** N equal tasks spread across 4 CPUs
within ±1; affinity pins never violated; no task migrated while Running.

### P1-5: Stack management

**Files:** `sched.rs`/`task.rs`, `memory.rs`, `linker.ld`.

PMM-backed stacks, guard page unmapped, per-CPU exception stack,
double-fault stack, canary + high-water mark, size decision (≥64 KiB,
target 256 KiB parity with x86). **Acceptance (proposed):** deliberate
recursion overflow in a test task → guard-page data abort → task killed,
kernel survives; watermark < 50 % in the normal boot/test workload.

### P1-6: Idle and PSCI power states

**Files:** `sched.rs`, `smp.rs`, new `psci.rs`, `main.rs`.

Per-CPU idle task; `wfi` with IRQs enabled and a work re-check; PSCI
`CPU_SUSPEND` for shallow idle; `CPU_OFF`/`AFFINITY_INFO` for hotplug;
`SYSTEM_OFF`/`RESET` for shutdown. **Acceptance (proposed):** idle CPU
wakes on SGI/timer with no lost wakeup over 100 000 idle cycles; 100
off/on hotplug cycles leak no stacks; shutdown powers off QEMU.

### P1-7: ARM64 IRQ framework and driver integration

**Files:** `src/kernel/irq.rs` (arch backend split), `gic.rs`, APDRV IRQ
imports later.

GIC IRQ domain (SPI/PPI/SGI allocation), handler registration, EOI,
affinity; make `kernel/irq.rs` arch-neutral so `docs/DRIVER_ABI.md`'s IRQ
imports can have an ARM64 implementation. **Acceptance (proposed):** a test
driver allocates an SPI, receives an injected interrupt, and releases it
with no inflight handler.

### P2-1: Per-CPU runqueues and work stealing

Replace the global table with per-CPU ready queues (priority ordered),
push/pull migration, load metrics, and a bounded stealing pass in idle.
**Acceptance (proposed):** 32 CPU-bound tasks on 4 CPUs distribute within
±1; a pinned task never moves; no lock contention regression (lock wait
counters).

### P2-2: GICv3 support

Redistributors, `ICC_*_EL1` system registers, affinity routing, LPIs/MSI
for APDRV. **Acceptance (proposed):** same SGI/timer/IPI tests on a
GICv3-only QEMU configuration.

### P2-3: One scheduler core, two arch backends

Extract `AegisSched64`'s policy/state machine and keep only the context
switch, timer, IPI and address-space operations arch-specific. This stops
the x86 and ARM64 schedulers from drifting (they are already very
different).

### P2-4: Observability

Scheduler trace, per-CPU load/switch/slice counters, watchdog, lockdep
reports, kdump on ARM64.

### P2-5: User-mode foundations

`TTBR0` per task with ASID, `TPIDR_EL0` TLS, `SP_EL0`/`SP_EL1` split,
`SP_EL1` per-task kernel stack, TLB shootdown, SVC syscall path, FP on
lower-EL entry. This is the prerequisite for Ring 3 on ARM64.

### P2-6: Topology/policy refinements

DTB CPU capacity, P/E detection without CPUID, per-policy slices, sched-ext
style pluggable policy parity.

### P2-7: Documentation reconciliation

Update `STATUS.md`, `AI_RESUME_AEGISFS_V4.md`,
`docs/ARM64_PORTING_ARCHITECTURE.md` and `SCHEDULER_DESIGN.md` (64 KiB vs
256 KiB stacks; 1/2/5/10 ticks vs 20/10/5/1 ticks) as items land.

---

## 6. Acceptance test plan (proposed, not executed)

### 6.1 Build and static gates

- `cargo check --target x86_64-unknown-none` (regression: x86 must stay
  green).
- `cargo check --target aarch64-aegis64.json` (the custom target).
- Static assertions: `MAX_CPUS <= SECONDARY_STACKS`; no `ELR_EL1`/
  `SPSR_EL1` access in `sched.rs`; no `MPIDR & 0xff` outside a documented
  Aff0 extractor; every exception vector entry present (16 stubs).
- Clippy/`cargo fmt --check` only if the project already enforces them
  (do not reformat unrelated code).

### 6.2 QEMU boot gates (aarch64 `virt`, DTB at `0x44000000`)

Proposed log assertions, not run:

1. `AegisARM64 SMP: 4 CPU(s) online` (BSP included) and one line per CPU
   with distinct MPIDR/index.
2. `AegisARM64 MMU: M/C/I enabled on cpu N` for every N.
3. `AegisARM64 GIC: cpu N interface online` for every N.
4. `AegisSchedARM64: idle task running on cpu N` for every N.
5. No `EXCEPTION` line for 60 s idle.

### 6.3 Scheduler functional and fairness

- Equal-priority pair: 50 % ± 2 % over 10 000 ticks.
- Three tasks: 33 % ± 2 % each.
- Priority test: High runs at least 4× Low over a fixed window.
- Yield/preempt interleave test (§P0-3).
- Sleep/wake: a task sleeping N ticks wakes within ±1 tick.
- Affinity: pinned task never runs elsewhere.
- Exit/reap: 10 000 spawn/exit cycles, slot count returns to baseline.

### 6.4 SMP concurrency and stress

- Ownership invariant (§P0-2) under SGI + timer storm, 10 minutes.
- Lockdep stress with console + spawn + kill.
- FP context test (§P0-4).
- Stack canary check on every switch; 8-CPU boot canaries intact.
- PMM/heap allocation storm from all CPUs after MMU-on fix; free-frame
  count returns to baseline (no double free).

### 6.5 Idle, hotplug and power

- 100 000 idle wakeups, no lost wakeup.
- 100 PSCI `CPU_OFF`/`CPU_ON` cycles, no stack/CPU-state leak.
- `CPU_SUSPEND` shallow idle resumes on timer.
- `SYSTEM_OFF` powers off QEMU.

### 6.6 Fault injection and negative tests

- Stack overflow → guard page fault → task killed, kernel alive.
- Bad PSCI target/return → clean fallback to UP.
- Spurious GIC INTID → no reschedule.
- Deliberate lock inversion → lockdep report, not a hang.
- Timer double-fire → no double tick.

### 6.7 x86 regression

Existing x86 boot-to-shell and the native test suite (AegisFS 24/25 with
the pre-existing network failure) must be unchanged. No ARM64 change may
alter x86 behaviour.

---

## 7. Risks and deadlocks to avoid

| # | Risk | Failure mode | Guard / mitigation |
|---|---|---|---|
| R1 | **Task aliasing across CPUs** — global `current` + `preempt()` on any CPU | Same task runs on two CPUs, corrupts its kernel stack (the x86 sleeper race, already fixed there) | Per-CPU `current`; `running_cpu` CAS invariant; gate preempt until per-CPU state exists |
| R2 | **Stale ELR/SPSR** saved from task context and rewritten after an IRQ switch | Task resumes at the wrong PC / unfair slices (A:B ≈ 1:50) | Frame-based switch: ELR/SPSR live on the task stack; never touch them in `sched.rs` |
| R3 | **Lock inversion** `SCHED` ↔ `SERIAL` ↔ GIC | Deadlock with IRQs off, whole system hangs | Documented order, lockdep, never print while holding a runqueue lock |
| R4 | **Lock held across context switch / released too early** | Another CPU picks a task whose SP is not saved yet | Raw lock handoff after the SP swap (x86 model) or per-CPU locks |
| R5 | **IRQ re-entrancy / DAIF unmask inside an exception** | Nested schedule, lost exception state | `preempt_count`; defer to IRQ exit; restore full DAIF from the token |
| R6 | **MMU-off secondaries sharing memory with MMU-on BSP** | Lost atomics, stale data, cache aliasing on real hardware | Enable MMU/caches on every core before any shared Rust/atomics |
| R7 | **LL/SC on non-cacheable memory** (MMU off) | Spinlock/atomics not guaranteed to make progress | MMU-on Normal memory; consider LSE atomics (`+lse`) for targets that support it |
| R8 | **Lost wakeup with `wfi`** | Idle core sleeps forever after work is queued | Check the resched flag under lock before `wfi`; `sev` after enqueue; enable IRQs before waiting |
| R9 | **PSCI MPIDR truncation** | Wrong core started or hang on multi-cluster systems | Full Aff3:0 target; validate with a synthetic DTB |
| R10 | **Stack overflow** (no guard, 16 KiB, adjacent stacks) | Silent corruption of another task's context | Guard page, canary, watermark, bigger stacks |
| R11 | **FP/SIMD clobber across tasks** | Arithmetic corruption, especially user apps | Save/restore or general-regs-only kernel |
| R12 | **Timer double-count** on multiple CPUs | Time and sleeps run N× fast | BSP-only global tick; per-CPU preemption counters |
| R13 | **EOI after context switch** | Resumed task inherits GIC running priority and stops receiving IRQs | Keep EOI-before-preempt (already correct); document it as an invariant |
| R14 | **Secondary IRQ before VBAR set** | Vector fetch at reset address → crash | Set `VBAR_EL1` and per-CPU stack before unmasking DAIF |
| R15 | **Recursive spinlock acquisition on one CPU** | Self-deadlock with IRQs off | Non-recursive lock + debug owner CPU check; `try_lock` in IRQ paths |
| R16 | **Priority inversion** (once blocking exists) | High-priority task stalls behind Low | Priority inheritance/futex PI or bounded critical sections |
| R17 | **Long IRQ-off console writes** | Latency spikes, watchdog risk | Keep serial critical sections short; per-CPU or lock-free ring buffer |
| R18 | **Panic without halt IPI** | Other cores keep running with corrupted state | Broadcast halt/stop SGI; serialise panic output with an owner flag |
| R19 | **Static stack array indexing** | CPU 7 overruns the array | Compile-time bounds + MPIDR→index map, never `Aff0+1` |
| R20 | **Unbounded spin without WFE** | Power/thermal and contention | WFE/SEV or queued lock |
| R21 | **Concurrent `src/` port** | File targets in this plan move or disappear | Re-check the tree before implementing each item; coordinate with the port owner |

---

## 8. Suggested milestones and exit criteria

| Milestone | Contents | Exit criteria (proposed) |
|---|---|---|
| **M0** | P0-1, P0-2, P0-7 | 4 CPUs enter Rust with MMU on, unique per-CPU state and `VBAR`; no cross-CPU schedule; lockdep clean |
| **M1** | P0-3, P0-4, P0-5, P0-6 | Frame-based switch, FP preserved, full vectors, SGI round-trip; fairness 50 % ± 2 % |
| **M2** | P1-1, P1-2, P1-3 | Task model parity, per-CPU timer, resched/halt IPIs; idle tasks on all CPUs |
| **M3** | P1-4 … P1-7 | Affinity/placement, guarded stacks, idle/PSCI, IRQ framework |
| **M4** | P2-1 … P2-7 | Per-CPU runqueues + stealing, GICv3, unified scheduler core, user-mode foundations |

---

## 9. Open decisions

1. **Converge or fork the scheduler?** Recommended: converge on one
   `AegisSched64` core with arch backends (P2-3). Until then, keep the ARM64
   scheduler explicitly single-CPU and labelled as such.
2. **Kernel FP policy:** save all q registers per switch vs
   general-regs-only kernel + lazy FP for user tasks. Lazy FP needs CPACR
   trapping and per-CPU ownership.
3. **GICv2 only or GICv3 too?** QEMU `virt` can do both; real ARM64 servers
   are GICv3. Design the IRQ layer so the GIC version is a backend.
4. **Stack size:** 16 KiB is clearly too small for parity; choose 64 KiB
   minimum, 256 KiB if AegisFS parity is required.
5. **Runqueue shape:** shared table + per-CPU current (x86 parity) first,
   per-CPU runqueues later. Do not jump to stealing before R1/R4 are fixed.
6. **PSCI idle mode:** platform-coordinated vs OS-initiated depends on
   firmware capabilities; gate on `PSCI_FEATURES`.

---

## 10. Non-claims and out of scope

- No runtime verification, benchmarking or hardware claim is made here.
- No code was modified. This is an implementation plan only.
- User-mode bring-up, EL2/EL3 transitions, GICv3 LPIs, IOMMU/SMMU, and
  driver-module loading on ARM64 are noted where they constrain SMP/sched
  design but are not planned in detail.
- The concurrent `src/` port may supersede individual findings; each work
  item should be re-validated against the tree before implementation.
