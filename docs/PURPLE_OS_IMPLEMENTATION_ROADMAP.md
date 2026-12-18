# Purple OS Implementation Roadmap

> **Updated 2026-12-16 — most phases below are complete.** This file
> originally predated the work; statuses now reflect the tree. The
> immediate Intel milestone remains a bounded render-context
> submission writing a verified completion marker, then an offscreen
> pixel test, then a compositor operation. AMD hardware support
> requires generation-specific initialization.

## Phase 0 — repository audit and spec gate
Status: **complete**. Specs exist: `docs/AEGISFS_V3_CONTRACT.md`
(authoritative), `docs/SYSTEM_OVERVIEW.md`, `docs/DRIVER_ABI.md`.

## Phase 1 — core interfaces and architecture freeze
Status: **substantially complete**. Stable contracts frozen in code +
docs: block/char VFS, driver lifecycle + DMA via ksym (`ksym.rs`,
24 imports), resource/logging surfaces. GUI ABI v1
(`docs/PURPLE_GUI_ABI.md`) and native ABIs `0x1000–0x111F` are versioned.

## Phase 2 — AegisFS v3 (+v4)
Status: **complete, locked in**. Unified v2/v3/v4 driver
(`src/fs/aegisfs_v4.rs`); v3 superblock extension, snapshots,
compression; v4 u64 geometry/tree mapping/journal hardening
(cases #1–#40). Format is locked — no changes without authorization.

## Phase 3 — storage image builder and GPT validation
Status: **complete**. `build/mkaegisfs_disk` (v2/v3/v4) +
`scripts/build_uefi_disk.py` (GPT + ESP).

## Phase 4 — UEFI boot and recovery
Status: **complete for boot** (signed `kernel.elf`/`kernel.sig` chain,
`AegisX64.efi` loader). Recovery = component-manifest verification +
updater diagnostics (`src/kernel/updater.rs`); no separate rescue
partition in the shipped image.

## Phase 5 — `.apdrv` ecosystem
Status: **complete as a platform**. APDRV v3 container + ABI v3
(metadata descriptor, match table, device handles; ABI v2 caps/exports
still accepted), dual-signed APDRVB category bundles, data-driven
discovery at `/System/Drivers/`, specificity-ordered PCI probing.
Specs: `docs/APDRV_FORMAT_SPECIFICATION.md`,
`docs/APDRVB_FORMAT_SPECIFICATION.md`, `docs/DRIVER_ABI.md`.

## Phase 6 — driver development program
Status: **in progress, per-driver**. Genuine modules: e1000, RTL8139
(signed QEMU RX/TX proof pending). Remaining category bundles are
fixtures; real work stays compiled-in (`src/drivers/`). GPU 3D
bring-up (forcewake/GGTT verified; command execution pending) is the
main open hardware item.

## Phase 7 — AegisDetect and trust
Status: **implemented and load-bearing** (boot, manifest, cmd.dtbase,
apps, drivers/bundles, ZYRIX repos). See `docs/SECURITY_MODEL.md`.
Ongoing: key custody discipline + sandbox-artifact hygiene.

## Phase 8 onward
Status: **ZYRIX kernel landed** (`src/zyrix/`, default-on
`zyrix-kernel` feature; formats in `docs/ZYRIX_FORMATS.md`); Package
Center GUI + signed end-to-end module proofs are the next milestones.
Experimental subsystems (eBPF/io_uring/hypervisor cores) remain
unexposed by design — see `docs/EXPERIMENTAL_SUBSYSTEMS.md`.
