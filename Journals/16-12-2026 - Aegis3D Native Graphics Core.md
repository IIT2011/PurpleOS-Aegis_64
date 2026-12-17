# 16-12-2026 - Aegis3D Native Graphics Core

## Summary

Added Aegis3D, an independent hardware-independent graphics substrate for
Purple OS, without touching the concurrently developed Liquid Glass
repository.

## Delivered

- New no-std crate `drivers-modules/aegis3d`:
  - capability truth model and device identity,
  - bounded GPU virtual address/buffer manager with ownership and quotas,
  - typed command buffers, validation and fence pool,
  - per-context graphics service with surfaces, pipelines, recovery and faults,
  - portable vec4 fixed-point shader IR, validator, reference executor and
    glass-oriented shader library,
  - deterministic software rasterizer with depth, shaders, bilinear sampling and
    alpha blending,
  - Intel GGTT/ring/forcewake primitives,
  - Adreno A6xx PM4 framing, ring and bring-up gating,
  - Virtio-GPU protocol, virtqueue and PCI capability model,
  - compositor contract with frame scheduling and honest backend selection,
  - diagnostics renderer,
  - Rust client API and transport trait.
- Kernel adapter `src/drivers/aegis3d.rs`, initialized after the existing GPU
  probes from `gpu3d::init`.
- Documentation: architecture, ABI/SDK contract, provenance/license review.

## Validation

- 160 Aegis3D host unit tests and 3 adversarial integration tests pass.
- x86-64 kernel `cargo check` passes with Aegis3D linked.
- A signed UEFI QEMU image built with the repository development Creator key
  booted to AegisShell. Aegis3D reported software backend and no hardware
  acceleration.

## Honest limits

- No physical Intel or Adreno GPU was available; no hardware 3D claim is made.
- The stock QEMU lacks Virtio-GPU, so a local QEMU 11.1.4 build with the
  device was used. Live 2D resource scanout at 1280x800 and compositor
  desktop mirroring were verified; screenshots are in `screenshots/`.
- Hardware shader codegen, Intel render submission and Adreno firmware/SMMU
  bring-up remain blocked or future work.
- Ring-3 transport is connected via native GPU syscall 0x1008 (Aegis3D
  opcodes 0x20..0x2d), with kernel-backed buffers, validated copies, software
  draw execution, fences and present; the SDK implements `SyscallTransport`.
- The compositor consumes the Aegis3D capability contract for blur decisions
  and status reporting, and `gpu3d diag` exposes diagnostics in the serial
  shell.
- Boot self-test exercises DMA-backed buffers, command validation, software
  rasterization and readback: `software self-test PASS pixel=0xffff0000`.
- Added the modern Virtio-PCI transport core, Virtio-GPU 2D control-queue
  driver logic, an Adreno command queue with fences/recovery, an ordered Adreno
  bring-up controller, and a portable shader optimizer.
- Added deterministic adversarial tests for memory, command and shader
  validators.
