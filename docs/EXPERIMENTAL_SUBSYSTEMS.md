# Experimental / advanced kernel subsystems

Status: current as of 2026-12-16. These modules live in `src/kernel/`,
compile into the kernel (`cargo check` covers them), and are wired to
the extent stated per item. **None of them is on the boot critical path**:
the system boots, mounts AegisFS, loads drivers, and reaches the shell
with all of them present but unused. Treat each as a tested core with
partial integration, not as a finished OS feature — the "Wired" column
below says exactly how far integration goes today.

| Subsystem | File | Size | Wired today | Honest status |
|---|---|---:|---|---|
| Topology-aware sched-ext scheduler | `src/kernel/topology_sched.rs` | ~205 lines | **Yes** — `select_best_cpu()` used by task placement; live policy switching via syscall `sched_setaffinity` path and Purple Monitor (`0x111a`, op 4); snapshot exposed in `MonitorSnapshot` | Functional. Discovers hybrid P/E cores (`CPUID.1AH`) and SMT/core/LLC hierarchy (`CPUID.0BH`); policies: `Balanced`, `GamingLowLatency`, `ThroughputBatch`, `PowerSave` |
| Gaming mode | `src/kernel/gaming.rs` | ~215 lines | Partially — controller registry + per-game profiles exist; consumed by desktop/gaming shell paths | Reversible low-latency optimizations (scheduler policy, motion quality tier, toast suppression) + HID gamepad state tracking. Not a boot-path feature |
| Health watchdog | `src/kernel/health.rs` | ~139 lines | Boot milestone timing recorded during init | Boot-phase timing + system-wide health watchdog counters; reporting/diagnostics surface, no automatic remediation |
| Unified event bus | `src/kernel/events.rs` | ~190 lines | Kernel-emitted events ring buffer (process lifecycle, VFS mutations, networking, memory pressure, security) | Bounded lock-protected ring; consumers are diagnostics/`secaudit`-style reporting. No userspace subscription ABI yet |
| Kernel updater | `src/kernel/updater.rs` | ~183 lines | Diagnostics only | Transactional update-payload verification (SHA-256 pre-check), rollback staging logic, AegisFS + trust-manifest health inspection for recovery. **No live OS self-update path is enabled** |
| eBPF-style VM | `src/kernel/ebpf.rs` | ~208 lines | **Core only** — verifier + interpreter present; no syscall attaches programs | Sandboxed loop-free bytecode (max 256 insns/program, 8 programs, 256 B stack). Intended for packet filtering/telemetry hooks. Not reachable from userspace today |
| io_uring-style I/O ring | `src/kernel/io_ring.rs` | ~309 lines | **Core only** — SQ/CQ ring types + DMA buffer registry present; no syscall front-end | `MAX_IO_RINGS=8`, depth 32, 16 registered DMA bufs designed. POSIX path still uses synchronous syscalls + `epoll`/`eventfd`/`timerfd` |
| Hypervisor | `src/kernel/hypervisor.rs` | ~180 lines | **Probe only** — VMX/SVM detection via CPUID/MSR (`VirtBackend` enum) | `MAX_VMS=4`, 8 mem slots/VM designed. No guest execution path is enabled; booting a guest is not supported |
| Livepatch / kdump | `src/kernel/livepatch.rs` | ~163 lines | **Core only** | Self-healing live-patch registry, hardware watchdog hooks, crash-dump scaffolding. No runtime patching of a live kernel image is performed |
| Containers (namespaces/cgroups) | `src/kernel/containers.rs` | ~117 lines | Partially — cgroup accounting hooks exist (e.g. execve uncharges cgroup memory) | `MAX_CGROUPS=16` lightweight isolation model (namespaces + control groups). There is no container runtime, image format, or init system; do not expect Docker-like semantics |
| Aegis3D graphics substrate | `drivers-modules/aegis3d/`, `src/drivers/aegis3d.rs`, `src/compositor/aegis3d.rs` | large | **Yes** — Ring-3 reaches it via native GPU syscall `0x1008` (opcodes `0x20..0x2d`); compositor contract; service executes commands and fences | Resource/command/fence service, shader IR + validator, deterministic software rasterizer (verified boots print `software self-test PASS`), Virtio-GPU protocol (2D scanout verified in QEMU; Virgl 3D host-validated, boot clear-probe falls back to 2D on the current headless host), Intel GGTT/forcewake and Adreno PM4 bring-up **primitives only** — no hardware 3D claim. Docs: `docs/AEGIS3D_ARCHITECTURE.md`, `AEGIS3D_ABI.md`, `AEGIS3D_PROVENANCE.md` |
| Glassy Engine (UI materials/animation) | `src/glassy/`, `src/compositor/glassy_bridge.rs` | ~1474 lines (coordinator) | **Yes** (compositor): drives dock lift, dock chrome material, launch bounce, window dragging; read-only Ring-3 query `0x1120` | 16 subengines on one shared fixed-step clock, bounded material registry (8 presets), surface store, 4 render fallback tiers. The engine's render list is currently disabled (`set_render_enabled(false)`) because rust-glass still draws desktop chrome; a future Glassy backend re-enables it. Docs: `docs/GLASSY_ENGINE.md` |
| Intel VT-d IOMMU | `src/drivers/iommu.rs` | ~1622 lines | **Opt-in only** (`iommu-enforce` build feature) — identity domain for enumerated PCI functions; DMA translation is off by default | DMAR/DRHD discovery, root/context tables, second-level translation, register-based invalidation. Needs a QEMU hardware run proving the full device inventory is covered before it can default on |
| TPM 1.2/2.0 | `src/drivers/tpm.rs` | ~1042 lines | Driver only — TIS/CRB command interface | **Not a trust root**: AegisDetect does not consume TPM state; boot trust remains UEFI Secure Boot + the embedded Creator modulus (`docs/SECURITY_MODEL.md`). No measured boot or sealing claims |

## Related advanced pieces (not experimental)

These are production-path and documented elsewhere: the preemptive SMP
scheduler itself (`src/kernel/task.rs`, `src/kernel/smp.rs`,
`sched_yield`/affinity syscalls), futexes scoped by CR3, `epoll`
(level + edge-triggered, `EPOLLONESHOT`), `eventfd2`, `timerfd`,
`ppoll`/`pselect6`, and the deferred-kill + syscall-boundary exit
machinery. See `docs/POSIX_CONFORMANCE_MATRIX.md` and `SCHEDULER_DESIGN.md`.

## Rules for these subsystems

1. Anything here must fail closed and stay off the boot critical path.
2. "Present in tree" ≠ "user-reachable": check the Wired column before
   claiming a feature (e.g. eBPF/io_uring/hypervisor have no syscall ABI).
3. New exposure (syscall, Purple ABI number, GUI call) requires a
   capability gate consistent with AegisDetect trust — see
   `docs/SECURITY_MODEL.md` — plus a guest test in `native test` /
   `ring3 test` or `scripts/test_qemu_posix.py`.
