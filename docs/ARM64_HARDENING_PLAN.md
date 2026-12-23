# AegisARM64 Kernel Hardening Plan

**Status:** audit + implementation plan. Documentation only.
**Date:** 2026-12-23.
**Tree:** repository `PurpleOS-Aegis-x86_64-ARM`, HEAD `56c59142`, plus
uncommitted changes from a working tree with in-flight ARM64 porting.
**Constraint:** this document was authored while another session was actively
porting `src/` to ARM64. It changes no code, no `drivers-modules/`, no `keys/`
and no build artifacts. Findings are source-inspection results, not runtime
results: **nothing in this document was built or executed as part of the audit,
and no mitigation listed here is claimed to be implemented or verified.**

Snapshot caveat: `src/arch/aarch64/vmm.rs`, `src/arch/aarch64/mm_vmm.rs`,
`src/arch/aarch64/mod.rs`, `src/arch/aarch64/memory.rs`, `src/arch/aarch64/sched.rs`,
`src/arch/aarch64/vectors.rs` and `src/main.rs` changed during the audit window.
Line numbers are from the snapshot read during this audit; re-read the
files before implementing any item. Some findings may already be fixed by the
in-flight port.

---

## 1. Purpose and the Aegisx64 working principles

The goal is ARM64 parity with the *principles* the x86_64 ("Aegisx64") kernel is
built on - not a line-for-line port - and an honest statement of the gaps.

The principles below are taken from the x64 code and from
`docs/SECURITY_MODEL.md` (especially §7b "Isolation hardening" and §8
"Explicit non-claims"):

| # | Aegisx64 principle | x64 evidence | ARM64 counterpart required |
|---|---|---|---|
| P1 | **Verify before use.** Boot and every component load passes AegisDetect; failure halts. | `src/main.rs` x64 path calls `security::aegis_detect::init/enforce_boot_policy`; `docs/AEGISDETECT_BOOT_TRUST.md` | ARM64 entry must run the same policy before drivers, or state explicitly that it does not (§6). |
| P2 | **Enable what the hardware offers, per core, before interrupts.** | `init_cpu_protections` (CR0.WP + CR4.SMEP/SMAP when CPUID) at VMM init and in `smp_ap_entry` before `sti` (`src/arch/x86_64/cpu.rs:126-140`, `src/kernel/smp.rs:100-104`) | Detect from `ID_AA64*` registers, enable on BSP *and* every AP before unmasking DAIF. |
| P3 | **Least privilege in the page tables.** | User code RX, stack W+NX, mprotect rejects W+X, module W^X (`src/kernel/task.rs`, `src/kernel/posix.rs:2605`, `src/kernel/apdrv.rs`) | W^X/NX via descriptor PXN/UXN + `SCTLR_EL1.WXN`, split kernel image. |
| P4 | **Sanitize at the boundary.** | TF/AC sanitized on interrupt entry, `clac`, `uaccess` STAC/CLAC around validated copies, canonical-address checks (`src/arch/x86_64/idt.rs:163-181`, `src/arch/x86_64/cpu.rs:79-113`, `src/mm/vmm.rs:339-361`) | Trap-frame hygiene, ESR/FAR validation, PAN toggles around user copies, VA/PA range checks. |
| P5 | **Fail closed.** | Bad trust → halt; user page in kernel space → error; no silent PTE overwrite (`src/mm/vmm.rs:611-651`) | Refuse bad DTB/PSCI/GIC/MMU state instead of continuing. |
| P6 | **Per-CPU state, not shared state.** | Per-CPU GDT/TSS + IST double-fault stack (`src/arch/x86_64/gdt.rs`) | Per-core SP_EL1, VBAR, GIC interface, timer, stacks, canary/keys. |
| P7 | **Actionable diagnostics, honest policy.** | Kernel fault prints RIP/RSP/CS/ERR/CR2 and broadcast-halts; user fault kills the task; residuals documented | Decode ESR/FAR/ELR, halt all cores, kill EL0 task once EL0 exists, document residuals. |
| P8 | **Regression evidence, not assertions.** | `run_vmm_ownership_tests` (`src/mm/vmm.rs:1176`), `usersep test`, VMM/driver suites | Real ARM64 page-table ownership tests, not a stats print (§4.2 F-M9). |

Priority legend: **P0** = integrity of the port, do before adding features;
**P1** = required before any EL0/user mode or driver loading; **P2** = defense in
depth; **P3** = future/optional.

---

## 2. Threat model

Assets: kernel integrity, task/address-space isolation, MMIO/device integrity,
boot trust.

In-scope adversaries: buggy or malicious EL0 code (future), a faulty signed
driver, a malicious device doing DMA, a malformed device tree, and plain kernel
bugs that turn into memory corruption.

Out of scope: EL2/EL3 firmware, physical attacks, and micro-architectural side
channels - a higher exception level can always compromise EL1.

---

## 3. Comparison table

### 3.1 Requested protection areas

| Area | Aegisx64 today | AegisARM64 today (snapshot) | Required | Priority |
|---|---|---|---|---|
| **W^X / NX - kernel image** | Not enforced: kernel text is identity-mapped RWX huge pages (tracked residual, `SECURITY_MODEL.md` §7b) | Not enforced. Initial identity blocks carry no PXN/UXN (`vmm.rs:229-247`); `SCTLR_EL1.WXN` is explicitly cleared (`vmm.rs:269`) on the theory that per-page PXN/UXN carry W^X, but the kernel image is never split/remapped at init | Split `.text` (RO+X), `.rodata` (RO+NX), `.data`/stacks (RW+NX); then set `WXN=1` | P0/P1 |
| **W^X / NX - user + modules** | Enforced: user code RX, stack W+NX (`src/kernel/task.rs:645-705`), `mprotect` rejects W+X (`posix.rs:2605`), APDRV W^X sections | N/A: no EL0 path and no ARM64 module loader in this tree | Same policy when EL0/loaders land | P1 |
| **NX encoding** | `PAGE_NO_EXECUTE` = PTE bit 63; `EFER.NXE` set in `boot.s` / `smp_trampoline.s` | `DESC_PXN`/`DESC_UXN` defined (`mod.rs:20-21`) and now used by the leaf-attribute helper (`vmm.rs:118-120`); not applied to the initial identity blocks | PXN/UXN on every descriptor; derive from (user, exec), not only from exec | P0 |
| **SMEP analogue** | `CR4.SMEP` when CPUID reports it | No. For executable mappings `attributes()` sets neither PXN nor UXN (`vmm.rs:118-120`), so a user executable page is also executable at EL1 | `PXN=1` on all EL0-accessible pages; `UXN=1` on all kernel pages | P1 (with EL0) |
| **PAN / SMAP analogue** | `CR4.SMAP` when CPUID + STAC/CLAC `uaccess` | Not detected and not enabled. `SCTLR_EL1.PAN` is never set; no PSTATE.PAN management | Detect `ID_AA64MMFR1_EL1.PAN`, set `SCTLR_EL1.PAN`, manage PSTATE.PAN around user copies (STAC/CLAC analogue) | P1 |
| **UAO** | N/A | Not set (`SCTLR_EL1.UAO/SPAN`). No user pages exist yet | Keep 0 and document; if SPAN semantics are used, document per ARM ARM revision | P2 |
| **KPTI / TTBR split** | No KPTI. Per-process PML4 with the kernel half shared; address space switched via CR3 (`create_pml4`, `switch_pml4`) | No KPTI. Single TTBR0 identity map; `TTBR1` disabled (`EPD1`); no per-task roots; ASID 0 | Parity first: per-task TTBR0 with the kernel region shared (today `L0[0]`). Then ASIDs. KPTI/TTBR1 split only after EL0 and a threat-model decision | P2 |
| **SCTLR.WXN** | N/A | Cleared (`vmm.rs:269`) | Set to 1 after the kernel image is split and all data/stack/device mappings are NX | P1 |
| **SCTLR.PAN** | N/A | Not set | Set when PAN is implemented | P1 |
| **SCTLR.UXN** | N/A | *Not an SCTLR field.* UXN is translation-table descriptor bit 54; see the NX row | Set UXN on kernel mappings and on user data; clear only for user executable pages | P0 |
| **SCTLR.SA / stack alignment** | N/A (no SP alignment check; x64 has no equivalent) | `SA` not set. SP is 16-byte aligned by construction (160/96-byte frames, 16-byte-aligned stacks) but not checked; `SPSel`/`SP_EL1` is never explicitly selected | `msr spsel, #1` + explicit `SP_EL1`, `SCTLR_EL1.SA=1`; document the 16-byte SP invariant; `SCTLR_EL1.A` after an access audit | P0/P1 |
| **Exception vector hygiene** | 256 IDT gates, distinct stubs, error-code normalization, IST for #DF, DPL3 gate for syscall, stack-alignment padding before dispatch, TF/AC sanitization (`interrupts.s:1531-1580`, `idt.rs`) | Partial. A 2 KiB-aligned table exists (`vectors.s:3-24`) but all 16 entries route to 4 stubs; FIQ maps to the SError stub; SError loops silently; no AP sets VBAR; no `isb` after the VBAR write; frame saves only x0-x18/x30 | 16 distinct entries with correct SP selection; full documented trap frame; SError/FIQ handling; per-core VBAR + `isb`; stack limit/alignment checks | P0 |
| **ESR/FAR handling** | Exception dispatcher prints RIP/RSP/CS/ERR/CR2 with page-fault reason bits; user faults terminate the task; kernel faults broadcast-halt (`idt.rs:163-285`) | Raw `esr_el1`/`far_el1`/`elr_el1` print then an endless WFI loop (`vectors.rs:29-46`); FAR read unconditionally; no EC/ISS decode; no core halt | Decode `EC/IL/ISS` (DFSC/WnR/FnV/EA for aborts), classify kernel vs EL0, dump registers, halt all cores (kernel) or kill the task (EL0) | P1 |
| **Per-core stacks + canaries** | Per-CPU TSS with `rsp0`, IST1 double-fault stack per CPU (`gdt.rs:67-104`); AP 16 KiB stack (`smp.rs:171-176`); no stack canary found | Boot stack is a hardcoded address `0x40100000` (`main.rs` `_start`); 8 x 16 KiB secondary stacks in `.bss` indexed unchecked (`smp.rs:17-41`); 8 x 16 KiB scheduler stacks (`sched.rs:22-27`); no guard pages, no canary, no stack-protector flags | Page-aligned per-core stacks with guard pages, dedicated exception/SError stacks, bounds-checked indexing, canary (stack-protector or PAC-RET), fill-pattern high-water tracking | P1 |
| **PSCI conduit validation** | N/A (ACPI/APIC trampoline) | DT `method` used directly; no `CurrentEL`/EL2/EL3 check; target MPIDR masked to Aff0; stack index `(ctx & 0xff)+1` unchecked; boot continues on CPU_ON failure (`smp.rs:53-141`) | Validate conduit against `CurrentEL` and `ID_AA64PFR0_EL1`; pass Aff3:0; bounds-check stack index; mask DAIF + `dsb` around the call; wait for online or degrade explicitly | P0 |
| **GIC security** | N/A (PIC/APIC) | GICv2 only (`gic.rs`), CPU interface assumed at `dist + 0x10000`; no IGROUPR/IPRIORITY policy for the timer PPI; `GICC_CTLR=1` group enable implicit; no `dsb`; hardcoded PPI 30; no GICv3 path although `mod.rs` and docs say GICv2/v3 | Validate DT regs, program group/priority/enable explicitly for both security states, add DSB, support GICv3 (ICC_* system registers + redistributor) or fail closed with a clear message | P1 |
| **MMU shareability / device attrs** | PAT: framebuffer WC, MMIO cache-disable/write-through, normal WB; identity-mapped MMIO apertures | Whole low 1 GiB mapped Device-nGnRnE; RAM uses SH_INNER with default attr index 0; only two MAIR attrs; no per-aperture device map; L1 index is `ram_base / 1 GiB` with no alignment/range check (`vmm.rs:228-254`); IPS hardcoded to 5 (`vmm.rs:260`) | Per-aperture Device-nGnRnE, Normal-NC for framebuffers, explicit AttrIndx everywhere, require 1 GiB-aligned RAM base (or compute index+offset), clamp RAM base to the VA space, derive IPS from `ID_AA64MMFR0_EL1.PARange` | P0 |
| **Pointer authentication** | N/A | Not detected, not enabled, no keys | Detect `ID_AA64ISAR1_EL1` APA/API (and ISAR2 APA3/GPA3), set `SCTLR_EL1.EnIA` (and EnIB), initialize keys, choose key scope (per-core vs per-task) deliberately, build with PAC-RET | P2 |
| **BTI** | N/A | Not detected, not enabled | Detect `ID_AA64PFR1_EL1.BT`, audit all indirect branches, add `bti c` landing pads (incl. assembly), enable SCTLR BT/BTI, build with BTI | P3 |
| **Cache maintenance** | N/A (coherent x86) | Initial `dsb ish`/`tlbi vmalle1`/`dsb ish`/`isb` only (`vmm.rs:262`); TLBI helper exists for page maps (`vmm.rs:87-101`); no `IC IALLU` before enabling the I-cache; no code-cache synchronization API | CTR_EL0-driven helpers: `DSB ISHST` -> TLBI -> `DSB ISH` -> `ISB`; `DC CVAU`/`DC CIVAC` + `IC IVAU` for code; invalidate I-cache before `SCTLR_EL1.I=1` | P1 |

Note on `SCTLR.UXN`: there is no UXN field in `SCTLR_EL1`. The request is
satisfied by the descriptor-level `UXN` bit (bit 54), covered in the NX and
SMEP rows above.

### 3.2 Additional ARM64-specific rows

| Area | Aegisx64 today | AegisARM64 today (snapshot) | Required | Priority |
|---|---|---|---|---|
| **Privilege level contract** | n/a | `_start` assumes entry at EL1; no `CurrentEL` check; `cpacr_el1`/`sctlr_el1` accesses would trap at EL2 (`main.rs` aarch64 `_start`) | Check `CurrentEL`; either drop EL2->EL1 with `HCR_EL2.RW`/`CPTR_EL2` setup or refuse with a diagnostic | P0 |
| **Per-core halt / reschedule** | `broadcast_halt`, resched/halt IPIs (`src/kernel/smp.rs:141-142`) | `broadcast_halt`/`broadcast_resched` are no-ops for ARM64 (`src/kernel/smp_arm64.rs`); APs park with IRQs masked | SGI-based halt/reschedule once APs run code; panic must stop every core | P1 |
| **FP/SIMD context** | (not audited here) | FP/SIMD enabled in `CPACR_EL1` but not saved/restored by the scheduler (`sched.rs:72-99` switches only x19-x30) | Save/restore `q0-q31`, `FPCR`, `FPSR` on task switch, or track ownership | P1 |
| **Boot trust** | AegisDetect + UEFI handoff + signed components | `aarch64_main` never calls `security::aegis_detect`; the DTB is unauthenticated; no ARM UEFI loader exists in `boot/`/`firmware/` | Port AegisDetect/AegisFS verification to the ARM boot path before drivers, or keep the non-claim explicit | P1 (trust track) |
| **DMA isolation** | VT-d driver, enforcement off by default (`SECURITY_MODEL.md` §8) | No ARM IOMMU (SMMU) support | SMMUv3 driver + enforced domain before claiming DMA isolation | P3 |
| **Page-table memory protection** | Kernel tables live in normal RW memory (same residual) | Tables are normal RW identity-mapped RAM; `DESC_SW_OWNED` is an ignored-bit software tag (`vmm.rs:38`) | Read-only page tables, refcounted ownership, no user-controlled writes into tables | P1 |

---

## 4. Audit findings

Severity: **High** = broken security invariant or likely memory corruption;
**Medium** = hardening/robustness gap; **Low** = hygiene.

### 4.1 Boot entry and mappings

- **F-A1 (Medium): DAIF is not masked at `_start`.** The aarch64 entry stub
  (`src/main.rs`, `_start` global_asm) sets SP and enables FP but never masks
  interrupts. VBAR is only written later in `aarch64_main`. If firmware enters
  with IRQs enabled and a pending interrupt arrives before VBAR is ours, the
  core vectors through firmware state.
  *Direction:* first instruction `msr daifset, #0xf`; only unmask after VBAR,
  GIC and the timer are ready.
- **F-A2 (High): boot stack is a hardcoded physical address with no guard and
  no `SPSel` contract.** `SP = 0x40100000`. If the core enters with `SPSel=0`,
  this writes `SP_EL0` and EL1 exceptions would use an uninitialized `SP_EL1`.
  The kernel image is assumed to fit below the stack with no link-time assert.
  *Direction:* explicit `msr spsel, #1`, stack symbols in the linker script,
  guard page, `ASSERT` on image/stack separation.
- **F-A3 (High): no privilege-level handling.** `CurrentEL` is never read. At
  EL2 (UEFI, QEMU with virtualization enabled) the `cpacr_el1`/`sctlr_el1`
  accesses trap and the port hangs with no message.
  *Direction:* `CurrentEL` check; EL2->EL1 drop with `HCR_EL2`/`CPTR_EL2`
  setup, or a clean refusal.
- **F-A4 (Medium): DTB-absence path continues half-initialized.** When
  `dtb::init` fails, vectors, PMM, MMU and heap are skipped, but execution
  continues to the GIC check and only halts there; any allocation would panic.
  *Direction:* fail closed with a clear message.
- **F-A5 (Low): early console uses the QEMU UART address before the DTB is
  parsed** (`serial::init` before `dtb::init`, `serial.rs:5`). On non-QEMU
  hardware the first write can abort with no vectors installed.
- **F-A6 (Low): linker script has no page alignment and no kernel/stack
  symbols** (`src/arch/aarch64/linker.ld`). `.text/.rodata/.data/.bss` are not
  page aligned, which blocks a W^X split, and there is no `__kernel_start/end`,
  `__stack_*`, or `ASSERT`.
- **F-A7 (Low): no frame pointers / unwind path**; panic output cannot
  backtrace. `force-frame-pointers` is not set for aarch64.

### 4.2 MMU and page-table manager (`vmm.rs`, `mm_vmm.rs`)

- **F-M1 (High): identity-map index assumes a 1 GiB-aligned RAM base.**
  `write_entry(l1, ram_base / 1GiB, ...)` truncates the offset inside the 1 GiB
  region while the L2 entries map from `ram_base`. A non-aligned base maps VA
  to the wrong PA (including the kernel's own code). No check that
  `ram_base < 512 GiB` before indexing L1 either.
  *Direction:* require `ram_base % 1GiB == 0` (fail closed) or build L2 entries
  keyed to the actual VA offset; validate the VA range.
- **F-M2 (High): initial kernel mapping is RWX and never re-split.** The L2 RAM
  blocks have no `PXN`/`UXN` and no explicit `AttrIndx`; nothing in the tree
  remaps the kernel image with `MAP_EXEC`/read-only after `init`.
  *Direction:* after the page-table manager is live, remap `.text` RO+X,
  rodata RO+NX, data/stack RW+NX, then set `WXN=1`.
- **F-M3 (High): executable mappings get no PXN/UXN at all.** `attributes()`
  sets `PXN|UXN` only when `MAP_EXEC` is clear (`vmm.rs:118-120`). A user
  executable page therefore stays EL1-executable (no SMEP), and a kernel
  executable page stays EL0-executable (no UXN).
  *Direction:* derive both bits from `(user, exec)`:
  kernel exec -> `UXN=1, PXN=0`; user exec -> `PXN=1, UXN=0`; non-exec -> both 1.
- **F-M4 (High): user mappings can be installed inside the shared kernel
  identity region.** `create_root` copies the kernel `L0[0]` entry
  (`vmm.rs:393-404`); `map`/`remap` accept any VA below the 48-bit limit
  without rejecting `MAP_USER` in that region. A user mapping at a kernel VA
  would descend into the shared kernel tables and could split/alter kernel
  blocks (making kernel memory EL0-accessible via AP bits).
  *Direction:* reject user mappings below the kernel/user boundary (x64 has
  the analogous `Cannot map user page in kernel space` check at
  `src/mm/vmm.rs:355-357`), and never mutate shared tables for private maps.
- **F-M5 (High): 2 MiB block split produces invalid L3 entries.** In
  `descend`, the child page descriptor is `(entry & !ADDR_MASK) | base + i*4K`,
  which keeps bit 1 = 0 from the L2 block descriptor. At level 3 a valid page
  descriptor requires bits[1:0] = `0b11`. Every page of the split block except
  the one immediately remapped would fault.
  *Direction:* set `DESC_TABLE_OR_PAGE` on split pages; add an
  `AT S1E1R`/translate test over the whole 2 MiB range after a split.
- **F-M6 (Medium): split invalidates only one VA.** `invalidate(block_base)` after
  replacing a 2 MiB block does not cover the other 511 pages; stale TLB entries
  can keep using the old block mapping.
  *Direction:* `tlbi vmalle1` or range/VA loop after a split.
- **F-M7 (Medium): `remap` silently replaces mappings with no ownership check
  and no old-frame return** (`vmm.rs:316-333`; `mm_vmm::map_page` always calls
  remap). This can leak frames and can replace kernel mappings from the user
  path. x64 refuses non-owned overwrite (`src/mm/vmm.rs:611-651`).
  *Direction:* `map` (must be empty) vs `protect` (same PA only) split; reject
  replacement of non-owned/shared entries; return the old frame for release.
- **F-M8 (Medium): `clone_root` copies leaf entries verbatim, including
  `DESC_SW_OWNED`** (`vmm.rs:504-509`). Until `clone_user_range` replaces them,
  both roots believe they own the same frames; destroying the child first
  double-frees them. x64 deep-copies inside `clone_pml4`.
  *Direction:* clear ownership on shared leaves or integrate the deep copy
  into the clone operation.
- **F-M9 (Medium): the ARM "ownership test" is not a test.**
  `mm_vmm::run_vmm_ownership_tests` prints root/page counters and returns
  `is_ready()` (`mm_vmm.rs:324-335`), claiming the x86 invariants hold "by
  design". There is no ARM64 equivalent of the x64 suite
  (`src/mm/vmm.rs:1176-1273`: user-in-kernel rejection, clone isolation, churn
  with no frame leak).
  *Direction:* port the suite to the ARM backend with the same assertions.
- **F-M10 (Medium): `destroy_root` can free the current root.** It checks only
  against the kernel root and performs no TLB invalidation or "not current"
  check (`vmm.rs:417-456`).
- **F-M11 (Medium): `split_huge_page` drops the original memory attributes.**
  The ARM wrapper remaps the page with `MAP_WRITE` only (`mm_vmm.rs:191-203`),
  so splitting a Device or framebuffer block silently turns that page into
  Normal cacheable memory.
- **F-M12 (Medium): no `nG` bit on user mappings and no ASID allocation.**
  TTBR0 ASID is 0 and every switch does `tlbi vmalle1` (`vmm.rs:406-415`).
  Correct today, but it is a global flush and blocks per-ASID isolation later.
- **F-M13 (Low): TCR/IPS are hardcoded.** `T0SZ=16`, `IPS=5` instead of
  `ID_AA64MMFR0_EL1.PARange`; no `A1`/`AS` decision for 16-bit ASIDs; TBI
  undocumented (`vmm.rs:257-266`).
- **F-M14 (Low): RAM mapping silently truncates at 1 GiB**
  (`min(512)` blocks, `vmm.rs:237`) while the PMM caps at 256 MiB
  (`memory.rs:14`). Document one limit and enforce it consistently.
- **F-M15 (Low): `SCTLR_EL1` is only partially written.** The code clears WXN
  and sets M/C/I; every other bit is whatever firmware left. No `SA`, `A`,
  `PAN`, `EnIA/EnIB`, BT/BTI, `IESB`, or endianness decision is made
  (`vmm.rs:267-281`).
- **F-M16 (Low): no I-cache invalidation before `SCTLR_EL1.I=1`.** Firmware may
  leave stale instruction lines for kernel addresses. Add `IC IALLU; DSB ISH;
  ISB` and use `CTR_EL0` line sizes.

### 4.3 Exception vectors and fault handling (`vectors.s`, `vectors.rs`)

- **F-V1 (High): the 16 architectural entries are not distinct.** All four
  groups (Current EL SP0, Current EL SPx, Lower EL AArch64, Lower EL AArch32)
  share the same four stubs (`vectors.s:9-24`). The SP0 group would run the
  handler on `SP_EL0` if `SPSel=0`.
- **F-V2 (High): FIQ is routed to the SError stub, and SError loops forever
  with no output** (`vectors.s:66-70`). A single asynchronous abort bricks the
  core with no diagnostic and no halt of the other cores.
- **F-V3 (High): synchronous faults always park one core forever**
  (`vectors.rs:29-46`) - no panic record, no broadcast halt, no stack dump,
  no user/kernel distinction. x64 kills the user task or halts all cores.
- **F-V4 (Medium): trap frame is incomplete for a real kernel.** It saves
  x0-x18 and x30 only (`vectors.s:26-52`). x19-x29 survive via the AAPCS only
  while the handler is a normal Rust function; there is no place to save
  `SP_EL0`, `TPIDR_EL0`, FP/SIMD or a full PSTATE for future EL0 entries.
- **F-V5 (Medium): `VBAR_EL1` is written without a following `ISB`, and only
  on the boot core** (`vectors.rs:11-15`). Secondaries run with whatever VBAR
  they had.
- **F-V6 (Medium): no stack limit, alignment or canary checks in the stubs.**
  `sub sp, sp, #160` keeps 16-byte alignment only if the interrupted SP was
  aligned; nothing detects overflow.
- **F-V7 (Low): IRQ handler hardcodes INTID 30 and has no storm/spurious
  accounting**; `preempt()` runs for every interrupt (`vectors.rs:17-27`).

### 4.4 SMP, PSCI and per-core state (`smp.rs`, `dtb.rs`)

- **F-S1 (High): secondary cores execute Rust with the MMU off.** After
  `PSCI CPU_ON` the AP starts at reset state (MMU off, so data accesses are
  Device-nGnRnE). `arm64_secondary_entry` immediately calls Rust code that uses
  atomics (`ONLINE.fetch_add`) and shared statics. Exclusive accesses and
  unaligned accesses are not architecturally sound on Device memory.
  *Direction:* set TTBR/TCR/MAIR/SCTLR, VBAR, `SPSel`/`SP_EL1` and DAIF in
  assembly, then enter Rust.
- **F-S2 (High): secondary-stack index is unchecked.** `sp = secondary_stacks +
  ((ctx & 0xff) + 1) * 16 KiB` with 8 stacks. Any context value >= 8 writes
  outside the array; two CPUs with the same Aff0 (different clusters) share a
  stack (`smp.rs:17-41`).
- **F-S3 (High): PSCI target affinity is truncated to Aff0.**
  `target_mpidr = target & 0xff` (`smp.rs:120-126`) - wrong core on any
  multi-cluster system. The context id is also this truncated value.
- **F-S4 (High): no PSCI conduit validation.** `method` from the DTB is used
  without checking `CurrentEL`, EL2/EL3 presence, `HCR_EL2.TSC`/`HCD` or
  `SCR_EL3.SMD`. HVC at EL1 without EL2, or SMC without EL3, is an
  undefined-instruction path into the vector table.
- **F-S5 (Medium): PSCI call protocol is loose.** No DAIF masking or `dsb`
  around the call, no wait/timeout for the AP to come online, and `ONLINE` is
  read immediately (`smp.rs:103-141`). The entry address is a VA, valid only
  while the kernel is identity mapped.
- **F-S6 (Medium): CPU_ON failure is fail-open.** Errors are printed but boot
   continues into the scheduler as if SMP succeeded.
- **F-S7 (Medium): APs have no MMU, VBAR, timer or GIC group state and park
  with IRQs masked; `broadcast_halt`/`broadcast_resched` are no-ops.** A panic
  on the BSP does not stop the APs.
- **F-S8 (Low): `PSCI_CPU_ON` is duplicated as a local constant** instead of
  using `mod.rs:25`; `MAX_SECONDARIES` is only referenced by `let _`.
- **F-S9 (Low): secondary stacks are 16-byte aligned only, unguarded, and
  indexed by raw MPIDR bits.**

### 4.5 Physical memory manager and DTB trust (`memory.rs`, `dtb.rs`)

- **F-P1 (High): reserved frames and allocated frames are the same bitmap bits.**
  `free_frames` will happily mark the kernel image, boot stack or DTB frames
  free if a caller passes their addresses (`memory.rs:152-185`), after which
  they can be reallocated. Add a reserved mask (or a watermark) enforced by
  the free path.
- **F-P2 (Medium): `free_frames` accepts unaligned addresses.**
  `(address - base) / FRAME_SIZE` truncates; an off-by-0x800 address frees the
  wrong frame (`memory.rs:157-169`). Validate `address % FRAME_SIZE == 0` and
  `count`.
- **F-P3 (High): kernel reservation is a hardcoded 2 MiB at the RAM base**
  (`memory.rs:92-96`), not derived from `__kernel_start/__kernel_end`. If the
  image grows or the load address differs from the DTB memory base, the
  reservation is wrong (and `saturating_sub` silently reserves frame 0 when
  the kernel is outside RAM).
- **F-P4 (Medium): the DTB window is reserved without validating it against
  the managed range** (`memory.rs:98-100`). A DTB outside the bitmap range is
  silently unprotected and can be overwritten by the allocator.
- **F-P5 (Medium): `/reserved-memory` and the FDT memory-reservation map are
  ignored.** Firmware-reserved regions can be handed out. The FDT header's
  `off_mem_rsvmap` is not parsed (`dtb.rs:82-111`).
- **F-P6 (Low): only the first `/memory` node is used; the PMM is capped at
  256 MiB** (`memory.rs:14`, `dtb.rs:147-150`).
- **F-P7 (Low): heap and allocator metadata have no guard pages or redzones**
  (`src/mm/heap.rs`); a heap overflow corrupts whatever follows.
- **F-P8 (Medium): the DTB is semantically trusted.** The parser is
  bounds-checked (good), but RAM base/size, GIC base, UART base, CPU list and
  PSCI conduit all flow directly into security-relevant setup (`dtb.rs`).
  Validate each value (alignment, range, overlap, known compatible strings)
  and fail closed. Note there is no DTB signature and none is planned - the
  bootloader is the trust root.

### 4.6 Scheduler and context (`sched.rs`)

- **F-C1 (High for future isolation): FP/SIMD state is not switched.**
  `CPACR_EL1` enables FP for EL1, the compiler emits NEON for bulk memory
  operations, and `arm64_switch_to` saves only x19-x30
  (`sched.rs:72-99`). Two tasks using SIMD leak register contents into each
  other - a direct cross-task data leak once tasks hold secrets.
- **F-C2 (Medium): no `TPIDR_EL0`/`SP_EL0` save/restore** - required before any
  EL0 task.
- **F-C3 (Medium): scheduler state is global, not per core**, with
  `static mut STACKS` + `unsafe impl Sync` (`sched.rs:22-27`). Only the BSP
  schedules today; AP scheduling would race.
- **F-C4 (Medium): task stacks have no guard page or canary** (`sched.rs:22-27`).
- **F-C5 (Medium): ELR/SPSR are restored without validation before `eret`**
  (`sched.rs:193-202`). A corrupted SPSR mode could `eret` to EL0 or with
  wrong DAIF. Validate the M[4:0] field and DAIF policy. The known fairness
  bug (A:B ~ 1:50, `STATUS.md`) is a symptom of this bookkeeping.
- **F-C6 (Low): no stack high-water or overflow detection.**

### 4.7 GIC and timer (`gic.rs`, `timer.rs`)

- **F-G1 (High): GICv2 only, while `mod.rs` and project docs say GICv2/v3.**
  The DT matcher accepts only `arm,cortex-a15-gic`/`arm,gic-400`
  (`dtb.rs:203-207`); a GICv3 platform halts at "no GICv2 found".
- **F-G2 (Medium): CPU interface is assumed at `dist + 0x10000`**
  (`gic.rs:19`) - true for QEMU virt GICv2, but the offset is
  integration-defined, and the DTB's second `reg` entry is ignored.
- **F-G3 (Medium): interrupt group/priority configuration is implicit.**
  No `IGROUPR` write for the timer PPI, `GICC_CTLR` is set to 1 without
  selecting the group for the current security state, no `DSB` after MMIO
  writes, and all other interrupts are left at reset state.
- **F-G4 (Medium): INTID 30 is hardcoded** instead of using the DT
  `interrupts` property; GICv3 uses different system-register accessors.
- **F-G5 (Medium): no per-CPU GIC/timer state.** `TICKS`/`INTERVAL` are
  globals, the timer is never programmed on APs, and `init_cpu_interface`
  silently returns if the distributor was not initialized first.
- **F-G6 (Medium): `CNTFRQ_EL0` is not validated.** Frequency 0 gives
  interval 0 and an interrupt storm (`timer.rs:9-18`).
- **F-G7 (Low): GIC base from the DTB is used without range/overlap checks;
  spurious INTID 1023 is not logged; `ISTATUS` is not checked in the
  handler.**

### 4.8 Toolchain and build configuration

- **F-T1 (Medium): no stack protector.** No `-Z stack-protector`, no
  `__stack_chk_guard`/`__stack_chk_fail`, no canary runtime anywhere in the
  tree.
- **F-T2 (Medium): no PAC/BTI build configuration.** No `branch-protection`
  or target features; `aarch64-aegis64.json` declares only `+strict-align`.
- **F-T3 (Low): no frame pointers** (`force-frame-pointers` absent).
- **F-T4 (Low): aarch64 rustflags lack the x64 parity flags**
  (`relocation-model=static`, `code-model=kernel`) in `.cargo/config.toml`.
- **F-T5 (Low): `overflow-checks = false` in both dev and release profiles**
  (`Cargo.toml`) - a shared x64/ARM64 residual worth a deliberate decision for
  security-sensitive code.
- **F-T6 (Low): no documented target-feature policy** (LSE atomics, PAC, BTI,
  MTE, CRC) for the custom target.

### 4.9 Trust and isolation posture

- **F-B1 (High): the ARM64 entry path performs no signature verification.**
  `aarch64_main` calls `purple_detect` but never `security::aegis_detect`
  (`src/main.rs`). The DTB, kernel image and any future driver are unverified
  on this path. `src/kernel/mod.rs` describes a trust chain that the entry
  point does not execute today.
- **F-B2 (High): there is no EL0 on ARM64.** No user mode, no syscall
  boundary, no per-task address space in use: the kernel is one identity-mapped
  address space running everything at EL1. The x64 task model (`task.rs`),
  `ring3`, `uaccess` and `usersep` are x86-gated; ARM64 has only a reduced
  task table (`task_arm64.rs`).
- **F-B3 (Medium): no SMMU/IOMMU on ARM64**, so DMA is fully trusted.

---

## 5. Prioritized work items

Each item lists the findings it closes, the files it targets, the work, and
proposed acceptance tests. **All tests are proposed and unrun.** Test IDs are
defined in §5.1.

### 5.1 Test definitions (proposed; none executed)

| ID | Test | Expected observation |
|---|---|---|
| `BUILD-1` | Build both targets (`x86_64-unknown-none` and the aarch64 command documented in `TESTING.md`) | Both succeed |
| `BOOT-1` | QEMU `virt` boot with DTB at 0x44000000 | Banner, MMU/heap/GIC/timer/scheduler lines; no exception dump for 60 s |
| `BOOT-2` | Same with `-smp 4` | Four CPUs online, no stack corruption |
| `BOOT-3` | Enter at EL2 (`-machine virtualization=on` or equivalent) | Clean EL2->EL1 drop, or a clean refusal message - never a hang |
| `BOOT-4` | Deliberately bad DTBs (unaligned RAM base, DTB outside RAM, PSCI conduit mismatch, GIC base in RAM) | Each case refuses with a specific diagnostic |
| `FAULT-1` | Self-test writes to a `.text` page from EL1 | Synchronous data abort, EC=0x25, permission-fault DFSC; full panic dump; every core halted |
| `FAULT-2` | Self-test branches into a `.data` page | Instruction abort EC=0x21; panic path |
| `FAULT-3` | `brk #0` / undefined instruction | Decoded ESR, panic dump, no silent loop |
| `STACK-1` | Recursive task overflows its stack | Guard-page fault at a known address, not silent corruption |
| `STACK-2` | `-smp 8` with Aff0 0..7 | Every secondary stack within its array; canary intact |
| `PMM-1` | Boot self-test: free a reserved frame, free an unaligned address, double free | All three rejected with errors; bitmap unchanged |
| `MMU-1` | Boot self-test: translate kernel text/data and a user page | Text = exec+RO, data = NX+RW, user = PXN and user-accessible |
| `SPLIT-1` | Split one 2 MiB block, then translate all 512 pages | Every page still maps correctly with preserved attributes |
| `VEC-1` | Static check of the vector table | 16 entries, 128-byte stride, distinct targets, no self-loop for SError |
| `PAC-1` | Corrupt a saved LR, return | Authentication fault through the decoded exception path |
| `BTI-1` | Indirect branch to a non-landing-pad address | BTI exception through the decoded path |
| `CACHE-1` | Write an instruction sequence to a writable page, clean+invalidate, execute | New instructions execute; stale ones never do |
| `FP-1` | Two tasks exchange NEON register contents | No cross-task leakage |
| `IRQ-1` | Timer tick + preemption under load | Ticks advance, tasks switch, spurious INTID logged, no storm |
| `STATIC-1` | `llvm-objdump -d` of the kernel | Stack canary loads/stores (or PAC prologue/epilogue) present in functions with arrays |

### 5.2 P0 - port integrity (do first)

#### ARM-H01 - Entry contract and fail-closed early boot
- **Findings:** F-A1..F-A5, F-A7.
- **Files:** `src/main.rs` (aarch64 `_start`/`aarch64_main`),
  `src/arch/aarch64/linker.ld`.
- **Work:** mask DAIF as the first instruction; read `CurrentEL` and either
  drop from EL2 (configure `HCR_EL2.RW`, `CPTR_EL2`, `CNTHCTL_EL2`,
  `MDCR_EL2`, then `eret` to EL1) or refuse with a message; select
  `SPSel=1` and set `SP_EL1` from a linker-defined stack with a guard page;
  add a link-time `ASSERT` for image/stack separation; make DTB failure halt;
  set frame pointers.
- **Acceptance:** `BUILD-1`, `BOOT-1`, `BOOT-3`, `BOOT-4`, plus a static
  check that the first instruction in the disassembly is `msr daifset`.

#### ARM-H02 - Exception vector and trap-frame foundation
- **Findings:** F-V1..F-V7.
- **Files:** `src/arch/aarch64/vectors.s`, `src/arch/aarch64/vectors.rs`.
- **Work:** 16 distinct entries for the four groups with the correct SP
  selection; `msr daifset, #0xf` at entry; a documented `TrapFrame` (at
  minimum x0-x30, ELR, SPSR, SP_EL0 for lower-EL entries; FP/SIMD deferred to
  ARM-H14); FIQ and SError stubs that print ESR/FAR/ELR and enter the panic
  path (use `ESB` before reading ESR for RAS if available); `isb` after
  `vbar_el1`; per-core VBAR in the AP entry; stack-limit and alignment
  assertions; spurious/storm accounting in the IRQ path.
- **Acceptance:** `FAULT-3`, `VEC-1`, `BOOT-1`, `IRQ-1`.

#### ARM-H03 - MMU attribute policy and mapping correctness
- **Findings:** F-M1..F-M6, F-M11, F-M13..F-M16.
- **Files:** `src/arch/aarch64/vmm.rs`, `src/arch/aarch64/mm_vmm.rs`.
- **Work:** validate `ram_base` (1 GiB alignment or correct index math, within
  the VA space); per-aperture Device mappings instead of all low 1 GiB;
  explicit `AttrIndx`, `SH`, `AF`, `nG`; correct PXN/UXN derivation from
  `(user, exec)`; reject user mappings in the shared kernel region; fix the
  split descriptor (`DESC_TABLE_OR_PAGE`) and range-invalidate after splits;
  derive IPS from `PARange`; set `SCTLR_EL1.SA`; make a full, documented SCTLR
  write; `IC IALLU` before `I=1`; keep `WXN=0` only until ARM-H06 lands.
- **Acceptance:** `BOOT-1`, `BOOT-4`, `MMU-1`, `SPLIT-1`, `FAULT-2`.

#### ARM-H04 - Secondary-core bring-up safety and PSCI
- **Findings:** F-S1..F-S9.
- **Files:** `src/arch/aarch64/smp.rs`, `src/arch/aarch64/dtb.rs`,
  `src/kernel/smp_arm64.rs`.
- **Work:** validate the PSCI conduit against `CurrentEL` and
  `ID_AA64PFR0_EL1` (EL2/EL3 presence), with `HCR_EL2.TSC/HCD` and
  `SCR_EL3.SMD` considered; use the full MPIDR affinity; bounds-check the
  stack index (and make stacks page-aligned with guards); mask DAIF and
  `dsb` around the call; wait for the AP with a timeout; fail closed or
  explicitly degrade on error; set up MMU, caches, VBAR, `SP_EL1` and
  `CPACR_EL1` in assembly before entering Rust; route halt/resched SGIs or
  keep APs parked by documented policy.
- **Acceptance:** `BOOT-2`, `STACK-2`, `BOOT-3`, `BOOT-4`, plus a CPU_ON
  failure injection test (bad function id) that must not corrupt memory.

#### ARM-H05 - PMM ownership invariants and DTB reservations
- **Findings:** F-P1..F-P6, F-P8.
- **Files:** `src/arch/aarch64/memory.rs`, `src/arch/aarch64/dtb.rs`.
- **Work:** separate reserved from allocated frames (reserved mask or
  watermark enforced on free); reject unaligned/out-of-range/double frees;
  reserve the kernel from linker symbols; validate the DTB range; parse
  `/reserved-memory` and the FDT memreserve map; validate all DTB-derived
  addresses (alignment, overlap with RAM, known compatible strings); make
  multiple memory nodes either supported or explicitly rejected.
- **Acceptance:** `PMM-1`, `BOOT-4`, `BUILD-1`.

### 5.3 P1 - required before EL0 / driver loading

#### ARM-H06 - Kernel-image W^X
- **Findings:** F-M2, F-M3, F-A6.
- **Files:** `src/arch/aarch64/linker.ld`, `src/arch/aarch64/vmm.rs`,
  `src/arch/aarch64/mm_vmm.rs`, `src/main.rs`.
- **Work:** page-align and export `.text/.rodata/.data/.bss` symbols; remap
  text RO+X (`PXN=0, UXN=1`), rodata RO+NX, data/stack/heap RW+NX after the
  page-table manager is up; set `SCTLR_EL1.WXN=1`; keep device/framebuffer
  mappings NX.
- **Acceptance:** `FAULT-1`, `FAULT-2`, `MMU-1`, `BOOT-1`.

#### ARM-H07 - ESR/FAR decoding and fault policy
- **Findings:** F-V2, F-V3, F-S7 (halt), F-G7 (spurious).
- **Files:** `src/arch/aarch64/vectors.rs`, `src/arch/aarch64/smp.rs`.
- **Work:** decode EC/IL/ISS; for data/instruction aborts decode DFSC/IFSC,
  WnR, FnV, EA, S1PTW; print all GPRs from the frame, ELR, SPSR, ESR, FAR,
  MPIDR; classify kernel (panic + halt all cores) vs lower-EL (future: kill
  task); never enter an unkillable silent loop.
- **Acceptance:** `FAULT-1`..`FAULT-3`.

#### ARM-H08 - Per-core stacks, guards, canaries
- **Findings:** F-A2, F-S9, F-C4, F-P7, F-V6, F-T1.
- **Files:** `src/arch/aarch64/smp.rs`, `src/arch/aarch64/sched.rs`,
  `src/arch/aarch64/linker.ld`, `.cargo/config.toml`, `src/kernel/*arm64*`.
- **Work:** page-aligned per-core boot/exception stacks with guard pages;
  dedicated SError/overflow stack swapped in by the vector stub; scheduler
  task stacks with guards; stack fill pattern + high-water check on switch;
  stack-protector (`-Z stack-protector=strong`, nightly) with
  `__stack_chk_guard` seeded from hardware entropy (`src/crypto/mod.rs` has
  RNDR on aarch64) or PAC-RET as an alternative (ARM-H13).
- **Acceptance:** `STACK-1`, `STACK-2`, `STATIC-1`.

#### ARM-H09 - PAN/UAO and user-access discipline
- **Findings:** comparison rows PAN/UAO/SMEP.
- **Files:** `src/arch/aarch64/vmm.rs`, `src/arch/aarch64/mod.rs`,
  new uaccess analogue (coordinate with the `uaccess` owner).
- **Work:** detect `ID_AA64MMFR1_EL1.PAN`; set `SCTLR_EL1.PAN`; implement
  `pan_disable`/`pan_enable` guard around validated user copies (STAC/CLAC
  analogue); keep UAO=0 and document; ensure PXN on all user mappings.
- **Acceptance:** `MMU-1`, plus a synthetic user page in a test root: EL1
  access faults while PAN=1, succeeds inside the guard, faults again after.

#### ARM-H10 - GIC and timer correctness
- **Findings:** F-G1..F-G7.
- **Files:** `src/arch/aarch64/gic.rs`, `src/arch/aarch64/timer.rs`,
  `src/arch/aarch64/dtb.rs`, `src/arch/aarch64/vectors.rs`.
- **Work:** validate GIC base(s); parse both `reg` entries; explicit
  `IGROUPR`/`IPRIORITYR`/`ISENABLER` and CPU-interface group enables with
  `dsb`; per-CPU timer interval/ticks and GIC interface state; validate
  `CNTFRQ_EL0`; add a GICv3 path (ICC_SRE, PMR, IAR1/EOIR1, redistributor) or
  fail closed with an explicit "GICv3 not supported yet" message; derive the
  timer INTID from the DT.
- **Acceptance:** `IRQ-1`, `BOOT-1`, `BOOT-2`.

#### ARM-H11 - Cache maintenance and TLB API
- **Findings:** F-M6, F-M16.
- **Files:** `src/arch/aarch64/vmm.rs`, `src/arch/aarch64/mod.rs`.
- **Work:** `CTR_EL0`-driven helpers (`dcache_clean_by_va`,
  `icache_invalidate_by_va`, `icache_invalidate_all`, `tlb_flush_va`,
  `tlb_flush_all`, `sync_instruction_stream`); use `DSB ISHST` -> TLBI ->
  `DSB ISH` -> `ISB`; invalidate I-cache before enabling it; document when
  each is required (page-table update, code load, DMA if non-coherent).
- **Acceptance:** `CACHE-1` (can be deferred until a code loader exists),
  `SPLIT-1`.

#### ARM-H12 - Build hardening flags
- **Findings:** F-T1..F-T6.
- **Files:** `.cargo/config.toml`, `aarch64-aegis64.json`, `Cargo.toml`.
- **Work:** pin aarch64 rustflags (`relocation-model=static`,
  `code-model=kernel`, `force-frame-pointers=yes`); decide and document
  target features (+lse, +pauth, +bti, +mte); keep `panic=abort`; make an
  explicit decision on `overflow-checks` for security-sensitive crates.
- **Acceptance:** `BUILD-1`, `STATIC-1`, `-v` build log shows every flag.

### 5.4 P2 - defense in depth

#### ARM-H13 - Pointer authentication (then BTI)
- **Findings:** F-T2.
- **Files:** `src/arch/aarch64/mod.rs`, `src/arch/aarch64/vmm.rs`,
  `.cargo/config.toml`, `aarch64-aegis64.json`.
- **Work:** detect APA/API (and APA3/GPA3), initialize `APIAKey`-family keys
  per core or per task, set `SCTLR_EL1.EnIA` (and `EnIB` when generic auth is
  used), build with `-Z branch-protection=pac-ret`; document key scope and
  task-migration consequences. BTI is a follow-up: detect `ID_AA64PFR1_EL1.BT`,
  audit every indirect branch (including `br x19` in the task trampoline and
  assembly entry points), add landing pads, enable SCTLR BT/BTI, build with
  BTI.
- **Acceptance:** `PAC-1`, then `BTI-1`; `BUILD-1`.

#### ARM-H14 - Per-CPU state block and context-switch completeness
- **Findings:** F-C1..F-C6.
- **Files:** `src/arch/aarch64/sched.rs`, `src/arch/aarch64/smp.rs`,
  `src/kernel/task_arm64.rs`.
- **Work:** `TPIDR_EL1` per-CPU block (id, stack limits, canary, timer, GIC
  state); save/restore FP/SIMD (`q0-q31`, `FPCR`, `FPSR`), `TPIDR_EL0`,
  `SP_EL0`; per-core run queues or an explicit "BSP-only scheduler" invariant;
  validate SPSR before `eret`; fix the ELR/SPSR fairness bug.
- **Acceptance:** `FP-1`, `IRQ-1`, `BOOT-2`.

#### ARM-H15 - Address-space groundwork for EL0
- **Findings:** F-M7, F-M8, F-M9, F-M10, F-M12.
- **Files:** `src/arch/aarch64/vmm.rs`, `src/arch/aarch64/mm_vmm.rs`,
  `src/arch/aarch64/memory.rs`.
- **Work:** per-task TTBR0 roots with the kernel region shared (parity with
  x64's per-process PML4); ASID allocator (`ID_AA64MMFR0_EL1.ASIDBits`,
  `TCR_EL1.A1/AS`); TLBI by ASID; deep-copy on clone or clear ownership on
  shared leaves; ownership-checked `protect`; port the x64 ownership suite
  with real assertions; KPTI/TTBR1 split only after a threat-model decision
  (x64 does not have KPTI either).
- **Acceptance:** `BOOT-1`, `MMU-1`, a true ARM64 ownership suite (no frame
  leaks after clone/destroy churn).

#### ARM-H16 - Trust-chain integration on ARM64
- **Findings:** F-B1.
- **Files:** `src/main.rs` (aarch64 path), `src/security/`,
  `src/fs/`, `src/kernel/storage.rs` (coordinate with the porting owner;
  this is the ARM64 port of AegisDetect/AegisFS/APDRV, currently paused per
  `AI_RESUME_AEGISFS_V4.md`).
- **Work:** run AegisDetect's policy before drivers/modules on the ARM path;
  define the ARM boot handoff (there is no UEFI loader today); keep the
  non-claim until integrated.
- **Acceptance:** boot with a tampered command database / component
  manifest halts before driver init; `BOOT-1` on a signed image.

#### ARM-H17 - DTB and PMM adversarial tests
- **Findings:** F-P8, F-M1, F-S2.
- **Files:** host test harness (e.g., `tools/` or `#[cfg(test)]` in `dtb.rs`),
  `src/arch/aarch64/dtb.rs`.
- **Work:** fuzz/truncate DTB inputs, wrong cell counts, overlapping memory
  nodes, huge sizes, unaligned bases, out-of-range addresses; assert the
  parser never panics and setup refuses bad values. Add PMM invariant tests.
- **Acceptance:** the test suite passes on the host and `BOOT-4` for the
  end-to-end cases.

### 5.5 P3 - future

- **ARM-H18 - MTE readiness:** detect `ID_AA64PFR1_EL1.MTE`, decide tag
  allocation and `SCTLR_EL1.TCF`, then use MTE for heap/page-table/stack
  tagging. Acceptance: tag fault on a deliberate heap overflow.
- **ARM-H19 - KPTI / TTBR1 split:** only if a threat model justifies it
  beyond x64 parity. Acceptance: user TTBR0 contains no kernel mapping while
  the kernel still handles exceptions through a trampoline.
- **ARM-H20 - Documentation refresh:** `docs/ARM64_PORTING_ARCHITECTURE.md`
  still says "no AArch64 boot path is implemented" while `STATUS.md` records
  QEMU bring-up; `docs/SECURITY_MODEL.md` has no ARM64 section; `TESTING.md`
  needs the ARM64 test matrix from §5.1. Keep claims aligned with what is
  actually verified.
- **ARM-H21 - SMMUv3 DMA isolation:** port the VT-d model (identity domain
  first, enforcement behind an opt-in feature) and only claim DMA isolation
  after the full device inventory is covered. Acceptance: a malicious-device
  test with an unowned DMA address is rejected with translation enforced.

---

## 6. What is NOT a security claim today

The following are explicitly **not** claimed for AegisARM64 at this
snapshot. This list is the ARM64 counterpart of `SECURITY_MODEL.md` §8 and
should be copied there once the port stabilizes.

1. **No user/kernel isolation on ARM64.** There is no EL0 path, no syscall
   boundary, no per-task address space in use. Everything runs at EL1 in one
   identity-mapped address space. `ring3`, `uaccess`, `usersep` and the x64
   task model are x86-gated.
2. **No KPTI or address-space separation.** The kernel identity map is
   shared into every root (`L0[0]`), exactly as the x64 kernel is mapped into
   every PML4.
3. **No W^X for the kernel image.** `SCTLR_EL1.WXN` is 0 and the initial
   identity blocks have no PXN/UXN. The leaf helpers can encode W^X, but the
   kernel's own mapping is not split or protected at init.
4. **No PAN/SMEP-equivalent enforcement.** PAN/UAO are not enabled; PXN/UXN
   are not applied to the initial mapping, and executable mappings get
   neither bit.
5. **No stack canaries, guard pages or stack-protector build flags.**
6. **No PAC, BTI or MTE.**
7. **No verified boot on the ARM64 path.** `aarch64_main` (the ARM entry) does
   not call AegisDetect; there is no ARM UEFI loader in this repo; the DTB is
   unauthenticated and trusted.
8. **No signed driver loading or AegisFS trust chain exercised on ARM64.**
   Per `AI_RESUME_AEGISFS_V4.md`, the ARM ports of AegisDetect, the APDRV
   loader and AegisFS were paused/cancelled; `src/kernel/mod.rs` describes an
   intended chain, not current behavior.
9. **No SMP scheduler.** Secondary cores are parked with IRQs masked; there
   are no IPIs, no halt broadcast, and a panic on one core does not stop the
   others.
10. **No hardware verification.** Project records claim QEMU bring-up only;
    this audit did not reproduce any of it. Nothing here is runtime-verified.
11. **No protection against malicious EL2/EL3/firmware.** A higher exception
    level can always compromise the kernel; PSCI/SMC results are trusted.
12. **No DMA isolation on ARM64.** There is no SMMU driver; devices are fully
    trusted.
13. **No cache or speculation side-channel mitigations** (and no KPTI).
14. **No FP/SIMD isolation between tasks** - the scheduler does not switch FP
    state, so cross-task register leakage is possible once tasks use SIMD.
15. **No ASLR on ARM64.**
16. **Page tables are writable kernel data.** No read-only tables, no MTE on
    tables.
17. **The PMM does not yet protect reserved frames from `free_frames`.**
18. **GIC/timer configuration trusts reset state and QEMU layout.** There is
    no GICv3 support, and GIC group/priority programming is implicit.
19. **The DTB is trusted input.** The parser bounds-checks the blob, but
    RAM/GIC/UART/PSCI values are accepted as authoritative.
20. **The ARM `run_vmm_ownership_tests` is not the x64 ownership suite.** It
    prints statistics and returns "ready".
21. **No claim that the in-flight port compiles or boots.** The tree was
    changing during this audit and was not built.
22. **No claim that any item in §5 exists until its acceptance test runs.**
    This document is a plan, not evidence of mitigation.

---

## 7. Sequencing and exit criteria

**Phase 0 (P0):** ARM-H01..H05.
Exit: `BUILD-1`, `BOOT-1`, `BOOT-2`, `BOOT-3`, `BOOT-4`, `FAULT-3`, `VEC-1`,
`PMM-1`, `SPLIT-1` pass; the port never silently continues after an MMU, DTB,
PSCI or PMM validation failure.

**Phase 1 (P1):** ARM-H06..H12.
Exit: `FAULT-1`, `FAULT-2`, `MMU-1`, `STACK-1`, `STACK-2`, `STATIC-1`,
`IRQ-1` pass; kernel text is RO+X, data/stacks are NX, WXN=1, and PAN is
enabled or explicitly documented as unavailable.

**Phase 2 (P2):** ARM-H13..H17.
Exit: `PAC-1` (then `BTI-1`), `FP-1`, a true ARM64 VMM ownership suite, the
DTB adversarial tests, and either AegisDetect on the ARM path or a re-affirmed
non-claim.

**Phase 3 (P3):** ARM-H18..H21 as the threat model justifies.

**Cross-cutting rule:** every item must keep `BUILD-1` green for both targets
and must not regress `BOOT-1` on x64 (the shared `mm/` surface is used by
both).

---

## 8. Open decisions for the project owner

1. **KPTI on ARM64:** parity with x64 (no KPTI) or stronger? This decides
   whether TTBR1 is ever used.
2. **Key/canary scope:** per-core, per-task, or global PAC keys and canary.
   This interacts with task migration.
3. **GICv3:** implement now or fail closed explicitly? `mod.rs` currently
   advertises v2/v3 while only v2 exists.
4. **AP scheduling:** keep secondaries parked (current) or bring up per-core
   run queues? Panic/halt semantics depend on it.
5. **EL0 timeline:** PAN/PXN/ASID/FP-context items are only testable once a
   minimal EL0 path exists; decide whether to stage them before or with it.
6. **Trust chain:** whether the ARM path must run AegisDetect before drivers
   (x64 principle P1) or whether ARM stays a development-only target with an
   explicit non-claim.
