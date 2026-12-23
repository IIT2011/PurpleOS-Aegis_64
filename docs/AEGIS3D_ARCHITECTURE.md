# Aegis3D Architecture

Status: 2026-12-16. This document describes the independent Aegis3D graphics
subsystem added to Purple OS. It does not describe, modify, or depend on the
Liquid Glass repository.

## 1. Existing graphics audit

Before Aegis3D, the repository already contained:

| Component | Current role |
|---|---|
| `src/drivers/gpu.rs` | Framebuffer/display controller: Bochs VBE, PCI display detection, page flipping, 2D fill/blit into the linear framebuffer. Intel and Virtio-GPU are detected; Intel display setup is not configured and Virtio-GPU falls back to VBE. |
| `src/drivers/gpu_accel.rs` | Vendor-facing command-stream scaffolding for Intel/AMD/NVIDIA. It owns ring-buffer state and does not claim a persistent hardware 3D queue. |
| `src/drivers/intel_gpu.rs` | A conservative Intel probe used on Alder Lake-P: forcewake acknowledgement, GGTT scratch PTE test where available, and a one-shot BCS0 ring completion probe. It tears the probe down and does not establish a persistent context. |
| `src/drivers/gpu3d.rs` | A substantial CPU rasterizer in Q16.16 fixed point: clipping, z-buffer, triangle setup, shading, textures, telemetry. It is the existing software fallback, not a hardware shader engine. |
| `src/compositor/` | Native framebuffer compositor, window and client surfaces, desktop drawing, VBE page-flip presentation. |
| `src/kernel/apdrv.rs` | Signed, dynamically loaded `.apdrv`/`.apdrvb` driver framework with AegisDetect trust enforcement, device matching, DMA/IRQ/firmware imports. |

Aegis3D preserves these interfaces. It adds a hardware-independent policy and
resource layer rather than replacing the display controller or the compositor.

## 2. Aegis3D layers

```text
Ring-3 application / SDK
  aegis3d::api::{GraphicsClient, GraphicsTransport}
        |
Native GPU syscall 0x1008 (Aegis3D opcodes 0x20..0x2d)
  aegis3d::abi  (repr(C) handles, device/buffer/surface/draw structs)
        |
Trusted kernel graphics service
  src/drivers/aegis3d.rs -> aegis3d::service::GraphicsService
        |            |
        |            +-- contexts, surfaces, pipelines, quotas, faults
        +-- memory::GpuMemoryManager   command::{CommandBuffer, FencePool}
        |
Backends
  Intel (architecture/probe primitives)   Adreno (architecture/PM4 gating)
  Virtio-GPU (protocol/queue model)        Software rasterizer (reference)
        |
Compositor contract
  aegis3d::compositor::{SurfaceDesc, FrameScheduler, BlurChainDesc, CompositorOps}
        |
Purple Desktop compositor / framebuffer
```

The Aegis3D core lives in the standalone no-std crate
`drivers-modules/aegis3d`. The kernel links it as a path dependency and owns a
single service instance in `src/drivers/aegis3d.rs`.

## 3. Capability truth rules

1. PCI/platform discovery is not acceleration.
2. A device ID alone advertises no feature bits.
3. A capability is set only after a corresponding operation was verified.
4. Virtio 2D scanout never implies 3D; Virgl is a separate negotiated feature.
5. Intel blitter ring execution is not a shader/3D pipeline.
6. Adreno register access is not possible until firmware, SMMU, clocks and
   power are available.
7. The software rasterizer is never reported as hardware acceleration.
8. `BackendStatus::hardware_accelerated()` is true only for a verified
   `Gpu2d`/`Gpu3d` level.

## 4. Backend status

| Backend | Implemented | Runtime status |
|---|---|---|
| Software reference rasterizer | Fixed-point triangle raster, depth test, fragment shader execution, bilinear texture sampling, alpha blend | Implemented and host-tested; QEMU boot initializes Aegis3D in software mode |
| Intel Gen9/Gen12 primitives | PCI identity table, GGTT PTE encode/decode and owner-isolated GGTT allocator, MI packet builder, bounded ring cursor, forcewake handshake, explicit render/blitter engine registers, capability translation | Implemented and host-tested. No Intel 3D queue was established. HD Graphics 530 (`8086:1912`) is discovery-only on Aegis64; the historical motherboard is unavailable. |
| AMD Radeon primitives | PM4 type-3 framing and builders, dword ring accounting, memory-domain layout/classification, 64-bit fence timeline with IH signalling/timeout/recovery, capability translation | Implemented and host-tested. PSP/SMU/GFX firmware, IH and display initialization are not verified, so no AMD acceleration is advertised. |
| Qualcomm Adreno | A6xx identity model, PM4 framing, bounded command queue with fences/timeout/recovery, ordered bring-up controller, power-state model | Queue and controller logic implemented and host-tested; physical bring-up remains blocked by GMU firmware, SMMU, clocks/power and platform support. Adreno 620 is not claimed as supported. |
| Virtio-GPU | Spec control structs, split-virtqueue model, modern PCI capability parsing, status/feature handshake, queue setup, notify/ISR, control-queue 2D driver logic (resource create/attach/scanout/transfer/flush/unref) | Implemented and live-tested in QEMU 11.1.4 with `virtio-gpu-pci`: 1280x800 resource scanout and desktop mirroring verified. |
| Virtio-GPU Virgl (3D) | Capset query, 3D context create/destroy, 3D resource create/attach/detach, `SUBMIT_3D`, 3D transfers, complete Virgl command encoder (blend, rasterizer, DSA, shader, vertex elements, surface, sampler objects; framebuffer, viewport, scissor, clear, draw, blit, copy-region, inline write), TGSI text emission lowered from the Aegis3D shader IR | Implemented. Host-validated against the installed virglrenderer 1.3.0 through its vtest server: the clear stream executed and read back correctly, and the complete triangle stream was accepted without a context error. On a PurpleOS boot under QEMU `virtio-gpu-gl-pci`, the context and command stream are accepted but the framebuffer clear did not reach the resource in the headless EGL environment, so the driver logs the probe result and stays on the verified 2D backend. |
| Shader compilation | Validated IR, optimizer (constant folding, copy propagation, DCE), reference executor | Portable compilation is implemented and tested. Hardware ISA encoders are explicitly unavailable; no unverified Intel/Adreno machine code is emitted. |

## 5. GPU memory

`GpuMemoryManager` owns a GPU virtual address range and a bounded table of
buffer objects. Every buffer records:

- owner context and globally unique handle,
- page-aligned GPU address and size,
- alignment, usage mask, memory class and format,
- optional kernel-owned DMA backing (`cpu_addr`, `dma_addr`, byte length),
- mapping count and allocation sequence.

Allocations are first-fit in the GPU address space with collision checks. Sizes
and quotas are checked with checked arithmetic. A context has its own quota in
addition to the service-wide limit. Backing memory must be page-aligned, large
enough, and attached by the trusted service; Ring 3 never supplies a DMA
address. `release_owner` revokes mappings and buffers when a context exits.

Limitations: the address allocator is a bounded first-fit table (256 buffers),
not a scalable interval tree. There is no IOMMU enforcement in this layer; the
kernel's DMA/IOMMU policy remains authoritative. A device without hardware
memory isolation relies on the service's handle and range validation.

## 6. Commands and synchronization

Applications build typed `Command` records. `CommandBuffer` enforces owner,
capacity, opcode validity, and a state machine (`Building -> Validated ->
Submitted -> Completed/Failed`). Validation checks every buffer offset/length
with overflow-safe arithmetic, surface and pipeline ownership, draw/dispatch
counts, and copy source/destination access.

`FencePool` tracks per-context fences with sequence numbers, bounded timeout
polling, completion, fault, timeout and release. No path busy-waits in the
kernel service; a backend or interrupt handler completes fences. A timed-out
batch is marked failed and a bounded fault record is kept. Context recovery
faults outstanding fences and returns the context to service.

## 7. Shader boundary

Shader programs are a portable vec4 fixed-point IR with explicit inputs,
texture slots, SSA-like register rules and one output register. The validator
rejects read-before-write, duplicate writes, invalid outputs, stage violations,
bad texture slots and unknown opcodes. The reference executor implements every
IR operation, including texture sampling through a compositor-supplied
environment.

The IR is the compilation boundary, not a claim of a common machine ISA.
`compile_hardware` returns `HardwareBackendUnavailable` for Intel Gen9 and
Adreno A6xx. A future backend must lower and verify the IR for its own ISA; the
same binary is never claimed to run on both.

## 8. Intel backend

Implemented from public hardware-interface facts and the existing Purple OS
probe conventions:

- PCI identity table for Skylake/Kaby Lake/Coffee Lake/Gen12 Xe devices,
- GGTT PTE address mask, present bit and alignment checks,
- MI NOOP / USER_INTERRUPT / FLUSH_DW / STORE_DWORD packet shapes,
- power-of-two ring cursor with wrap and space accounting,
- bounded forcewake request/ack/release handshake over an MMIO trait,
- capability translation that yields no feature bits from a PCI match.

Not implemented: Gen9 render engine context setup, command streamer submission
for 3D, shader codegen, hardware interrupt fences, display pipe programming,
and GPU reset. These are not claimed. The existing separate ADL-P probe remains
the only Intel hardware-touching path.

## 9. Adreno backend

`adreno.rs` models Adreno 620 (A6xx, Snapdragon 765) without inventing register
offsets. It provides PM4 packet framing, a bounded ring cursor, a power-state
machine, and a bring-up gate requiring, in order: platform device, registers,
power, clocks, SMMU, authenticated GMU firmware, and a verified GPU ID.

The GPU ID defaults to zero, meaning "not read", never a guessed value.
Capabilities remain empty even when ring prerequisites are satisfied. Shader
ISA encoding, ring registers, GMU firmware protocol and SMMU programming are
blocked by unavailable documentation/firmware in this environment.

The kernel adapter owns an `AdrenoProbe` and exposes
`register_adreno_platform(AdrenoPlatformDevice)` for board/firmware code that
has a real, page-aligned MMIO aperture and IRQ. No supported target enumerates
one yet, so the probe stays absent and Adreno never becomes the selected
backend (a blocked Adreno backend would drop the compositor's verified
software capabilities). `gpu3d diag` always prints the Adreno candidate state
(`platform not discovered` or the aperture plus the first bring-up blocker),
and a registered platform is also logged at boot. Registering a device grants
nothing: the bring-up gate still requires power, clocks, SMMU, authenticated
GMU firmware and a verified GPU ID before the ring is permitted, and even then
the backend advertises zero features.

## 10. Virtio-GPU

`virtio_gpu.rs` defines the control header and command structures for both the
2D and 3D halves of the specification (including capsets, 3D resource creation,
3D transfers and `SUBMIT_3D`), split-virtqueue descriptor management, PCI
vendor capabilities and feature negotiation. It requires `VIRTIO_F_VERSION_1`,
rejects unrequested features, and treats `VIRTIO_GPU_F_VIRGL` as the only basis
for a possible 3D classification.

`virtio_2d.rs` implements the 2D control path (create/attach/scanout/transfer/
flush/unref). `virtio_3d.rs` implements the 3D control path on top of the same
control queue: capset query (`GET_CAPSET_INFO`/`GET_CAPSET`), context lifecycle,
3D resource lifecycle, context attach/detach, `SUBMIT_3D`, and 3D transfers.
`virgl.rs` is the guest-side Virgl command encoder, and `tgsi.rs` lowers the
Aegis3D shader IR to TGSI text.

The 2D scanout is live-tested in QEMU 11.1.4. The 3D path is validated on the
host against virglrenderer 1.3.0 through its vtest server
(`scripts/test_virgl_vtest.py`): the clear stream executes and reads back, and
the complete triangle stream is accepted by the host. At boot the kernel probes
a Virgl context when the device offers `VIRTIO_GPU_F_VIRGL` and only reports
`gpu-3d` after a submitted clear was read back with the expected pixel; on the
current headless QEMU/EGL host the clear does not reach the resource, so the
probe is logged and the driver reports the verified 2D backend instead. The
scanout resource always stays on the 2D display contract.

## 11. Compositor contract

`compositor.rs` defines the stable, glass-agnostic boundary: surface
descriptions, damage rectangles, frame records, double/triple-buffered frame
scheduling, a 100 Hz frame pacer, blur-chain descriptors, backend capability
reporting, and the `CompositorOps` trait. Backend selection prefers a verified
GPU level but always retains the software path. Uninitialized or merely
detected devices are not selected.

The contract supports the operations needed by glass-style rendering --
render-to-texture, sampling, multipass blur chains, alpha compositing, SDF
rounded rectangles, refraction and chromatic dispersion capability bits -- but
the bits are enabled only when a backend has verified them. In the current
software backend, blur chains and SDF are available; refraction and chromatic
dispersion are not.

No Liquid Glass source or integration file is imported or modified.

## 12. Security invariants

- Per-context handle ownership is checked on every resource operation.
- Command buffers are validated before submission; raw hardware commands are
  not exposed to applications.
- Buffer offsets and lengths use checked arithmetic.
- DMA backing is kernel-bound and page-aligned.
- Per-context and global quotas bound memory use.
- Fences are owner-checked and time out into a fault record.
- Context teardown revokes mappings and releases resources.
- Hardware MMIO remains kernel-only; `GraphicsService` exposes no register
  access.
- APDRV authentication and AegisDetect are unchanged.

## 13. Boot integration

`src/drivers/aegis3d.rs` initializes the service from `gpu3d::init`, after the
low-level GPU probes. It reads the existing GPU and 3D engine state without
nested locks and logs the verified backend level. In the validated QEMU boot it
reports:

```text
Aegis3D: backend=software level=software hardware-acceleration=no
Aegis3D: reason=CPU reference rasterizer
```

## 14. Validation and limitations

- 160 unit tests and 3 adversarial integration tests pass on the host target for the Aegis3D crate; the 14 SDK tests also pass.
- The x86-64 kernel `cargo check` passes with Aegis3D linked.
- A signed UEFI test image built with the repository's development Creator key
  booted in QEMU to the AegisShell prompt with Aegis3D initialized in software
  mode. `gpu3d diag` printed the live diagnostic report with
  `hardware acceleration: no`, and the boot self-test rasterized a triangle:
  `Aegis3D: software self-test PASS pixel=0xffff0000`.
- A locally built QEMU 11.1.4 with Virtio-GPU was used to validate live 2D
  scanout. The compositor desktop was mirrored to the virtual GPU and the
  backend reported `virtio-gpu-2d` / `gpu-2d` with hardware acceleration for
  2D display. Screenshots are in `screenshots/aegis3d_virtio_2d.png` and
  `screenshots/aegis3d_virtio_desktop_final.png`.
- No physical Intel or Adreno GPU validation was possible in this environment.
- The stock QEMU build lacks Virtio-GPU; a local upstream QEMU build was used for the live scanout test.
- Ring-3 transport is connected through native GPU syscall `0x1008`
  (Aegis3D opcodes `0x20..0x2d`) with kernel-backed buffers, validated
  copy-in/copy-out, software draw execution, fences and presentation.
- The active compositor consumes the Aegis3D capability contract for blur
  decisions and status reporting.
- `gpu3d diag` is available in the serial shell (verified in QEMU).
- The Virtio-GPU Virgl path was validated on the host against virglrenderer
  1.3.0's vtest server: the Aegis3D clear stream executed and was read back
  correctly, and the complete triangle stream (TGSI shaders, state objects,
  vertex elements, draw, teardown) was accepted without a context error. The
  vtest harness renders a control draw from virglrenderer's own test suite, but
  pixel-level verification of the Aegis3D triangle draw in that harness is
  still open.
- A signed UEFI image built with the rotated Creator key booted in QEMU with
  `virtio-gpu-gl-pci` to the AegisShell. The Virgl context, capset data and
  command streams were accepted by the host, and GL transfers round-tripped,
  but a probe clear did not become visible in either a 3D-created or a classic
  2D resource in the headless EGL environment. The driver therefore reports the
  verified `virtio-gpu-2d` backend and the desktop runs on the VBE framebuffer.
  The Virgl engine stays implemented and is selected automatically on a host
  where the clear probe succeeds.
- Hardware shader ISA translation, Intel 3D submission and physical Adreno
  bring-up remain future work and are not reported as complete.
- Adreno physical bring-up requires an Aegis64-capable platform with GPU
  registers, authenticated GMU firmware, SMMU/clocks/power control. Android's
  KGSL device in the development container is not an Aegis64 driver and was not
  used as a substitute.
- An external security audit requires an independent auditor. The internal
  evidence is `clippy --all-targets -D warnings` plus deterministic adversarial
  tests; it is not represented as an external audit.
