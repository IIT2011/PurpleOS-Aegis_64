# Aegis3D Source Provenance and License Review

Status: 2026-12-16

## 1. Licensing

Aegis3D is part of Purple OS and is made available under the repository's
PurpleOS/Aegis64 license terms. The `aegis3d` crate declares
`LicenseRef-PurpleOS-Aegis64` because it is an original component of this
repository, not a separately licensed third-party dependency.

No third-party source code was imported into Aegis3D. The crate has no
external Cargo dependencies.

## 2. What was referenced

The following are public hardware/software interface specifications and
architectural facts, used to write independent implementations:

- **Virtio-GPU / Virtio-PCI**: the public Virtio specification and the
  conventional C structure layouts for control commands, split virtqueues and
  PCI capabilities. Aegis3D defines its own Rust types; no C source was copied.
- **Intel graphics**: public descriptions of PCI device identities, GGTT page
  table entries, MI command opcodes, forcewake registers, and ring-buffer
  discipline. These are hardware interface facts also represented in the
  pre-existing Purple OS Intel probe. Aegis3D does not include i915/xe source.
- **Qualcomm Adreno**: publicly documented A6xx family architecture, the
  existence of GMU firmware/SMMU/clock/power dependencies, and the PM4
  packet-header framing used by Adreno command streams. No MSM/KGSL source was
  copied, and no register sequence is invented where public documentation is
  unavailable.
- **Intel/AMD/NVIDIA PCI IDs**: public vendor-assigned identifiers.

Architectural ideas such as a GPU virtual address manager, command validation,
fences, and a compositor contract are standard operating-system design
concepts. Their Aegis3D implementation was written for this repository.

## 3. What is original in this change

- The `aegis3d` crate's module decomposition and all Rust source.
- The capability truth model and conservative backend-status translation.
- The bounded GPU VA allocator, ownership accounting and quota checks.
- The command buffer validator and fence pool.
- The fixed-point shader IR, validator and reference executor.
- The software triangle rasterizer with depth and shader execution.
- The Virtio-GPU protocol/queue model (types written for this project).
- The Intel and Adreno architecture abstractions and bring-up gates.
- The compositor contract and diagnostics renderer.
- The kernel adapter `src/drivers/aegis3d.rs` and its boot integration.

## 4. Firmware

No GPU firmware is included, embedded, or redistributed by this change.
Adreno GMU firmware and Intel GuC/HuC firmware remain the property of their
vendors and are subject to their own distribution terms. Aegis3D records the
absence of firmware as a bring-up blocker rather than bundling it.

## 5. Trademarks

Intel, Iris, HD Graphics, Qualcomm, Snapdragon and Adreno are trademarks of
their respective owners. They are used descriptively for hardware
identification. Purple OS/Aegis64 does not claim affiliation with those
vendors.

## 6. Review checklist

- [x] No Linux DRM/KMS/Mesa source copied.
- [x] No i915, xe, MSM or KGSL source copied.
- [x] No external Cargo dependency added to `aegis3d`.
- [x] No firmware redistributed.
- [x] Public specifications used as interface facts.
- [x] Aegis64-specific code identified separately from vendor interface data.
- [x] No claim of vendor endorsement or compatibility certification.

## 7. Remaining provenance work

Before shipping a hardware backend, the implementing agent must add:

1. the exact public document/revision used,
2. a register/command table with page references,
3. a diff-level review confirming no GPL source was copied,
4. firmware license and redistribution decision,
5. hardware validation evidence and the device/firmware revision.

None of those is satisfied for Intel 3D, Adreno 3D, or hardware shader
codegen at this time.
