# Aegis3D ABI and SDK Contract

Version: `AEGIS3D_ABI = 1`

This is the public contract for native Aegis64 clients. It is a Purple OS
graphics API, not Vulkan, OpenGL, or a re-implementation of either. No Vulkan
or OpenGL compatibility is claimed.

## 1. Handles and ownership

`Handle(u32)` is the ABI primitive. Zero is invalid. Typed aliases
(`ContextId`, `BufferId`, `SurfaceId`, `PipelineId`, `FenceId`) document intent
but share the same wire representation.

- Every resource is owned by exactly one context.
- A context belongs to one process/user pair at creation.
- Operations carrying another context's handle fail with `PermissionDenied`.
- Handles are not file descriptors and are not inherited across processes.
- Destruction revokes the handle and all mappings owned by it.

## 2. Status codes

| Code | Value | Meaning |
|---|---:|---|
| `Ok` | 0 | success |
| `InvalidArgument` | -1 | malformed or zero-sized request |
| `InvalidHandle` | -2 | unknown handle |
| `PermissionDenied` | -3 | wrong owner or insufficient usage |
| `QuotaExceeded` | -4 | per-context or global quota |
| `OutOfMemory` | -5 | table/slot exhaustion |
| `OutOfRange` | -6 | offset/length/address outside the resource |
| `Busy` | -7 | mappings or in-flight work |
| `Timeout` | -8 | fence deadline elapsed |
| `Unsupported` | -9 | capability not advertised or backend absent |
| `DeviceLost` | -10 | GPU reset/removal |
| `CorruptCommand` | -11 | unknown/malformed command |
| `InvalidState` | -12 | wrong lifecycle state |
| `AlreadyMapped` | -13 | duplicate backing operation |
| `NotMapped` | -14 | missing backing/mapping |
| `BackendUnavailable` | -15 | driver did not initialize |

## 3. Core structures

All are `repr(C)`, little-endian on Aegis64.

### Device information

`Aegis3dDeviceInfo`: magic `0x41334431` ("A3D1"), ABI version, vendor/device
IDs, GPU generation, backend kind, 64 feature bits split into low/high words,
local memory bytes, GPU VA width, queue count, maximum render target and
maximum 2D texture dimension.

### Buffer information

`Aegis3dBufferInfo`: buffer handle, owner context, GPU address, size,
alignment, usage mask, format, mapped flag, reserved word.

### Surface information

`Aegis3dSurfaceInfo`: surface handle, width, height, stride, pixel format,
backing buffer, blend mode, reserved word.

### Draw and dispatch

`Aegis3dDrawInfo`: pipeline, vertex buffer, vertex offset/count, index buffer,
index count, instance count, target surface.

`Aegis3dDispatchInfo`: compute pipeline and group counts X/Y/Z.

### Presentation

`Aegis3dPresentInfo`: surface, fence, destination x/y, present mode, reserved.

### Statistics and faults

`Aegis3dStats`: buffer count, allocated/peak bytes, GPU VA used, submissions,
completed/timed-out/rejected counts, contexts, active backend, hardware
accelerated flag.

`Aegis3dFault`: code, context, resource, address, sequence, tick.

## 4. Pixel formats

| Value | Format | Bytes/pixel |
|---:|---|---:|
| 1 | `Rgba8Unorm` | 4 |
| 2 | `Bgra8Unorm` | 4 |
| 3 | `R8Unorm` | 1 |
| 4 | `Rg8Unorm` | 2 |
| 5 | `Depth32Float` | 4 |

Surfaces reject depth formats. Stride must be at least `width * bytes_per_pixel`
and `height * stride` must not overflow.

## 5. Command opcodes

| Value | Operation | Validated resources |
|---:|---|---|
| 0 | `Nop` | none |
| 1 | `BindVertexBuffer` | read range in vertex buffer |
| 2 | `BindIndexBuffer` | read range in index buffer |
| 3 | `BindUniformBuffer` | read range, slot |
| 4 | `BindTexture` | readable texture buffer, slot < 32 |
| 5 | `SetPipeline` | owned, ready pipeline |
| 6 | `Draw` | owned vertex buffer, nonzero counts, owned surface |
| 7 | `Dispatch` | owned compute pipeline, nonzero groups |
| 8 | `CopyBuffer` | readable source, writable destination, equal ranges |
| 9 | `FillBuffer` | writable destination range |
| 10 | `Present` | owned ready surface |
| 11 | `Signal` | none |

The command is a fixed `repr(C)` record. The `resource` and `aux` fields are
opaque handles interpreted by the validator according to the opcode. A command
with an unknown opcode is rejected before execution.

Command-buffer states are `Building`, `Validated`, `Submitted`, `Completed`,
`Failed`. Transitions are enforced; a submitted batch cannot be appended to.

## 6. Fences

A fence has an owner, monotonically increasing sequence, state, submission
tick, timeout and completion tick. States: `Free`, `Pending`, `Completed`,
`TimedOut`, `Faulted`.

- Timeout is detected by bounded polling against the 100 Hz tick.
- A timed-out batch is failed and cannot be completed later.
- A pending fence cannot be released.
- Context recovery faults all outstanding fences for that context.

## 7. Shader IR

The shader ABI is a portable vec4 Q16.16 instruction set:

| Value | Operation | Sources |
|---:|---|---:|
| 0 | `Mov` | 1 |
| 1 | `Add` | 2 |
| 2 | `Sub` | 2 |
| 3 | `Mul` | 2 |
| 4 | `Mad` | 3 |
| 5 | `Min` | 2 |
| 6 | `Max` | 2 |
| 7 | `Dot` | 2 |
| 8 | `Normalize` | 1 |
| 9 | `Sqrt` | 1 |
| 10 | `Mix` | 3 |
| 11 | `Sample2D` | 2 (UV, texture slot) |
| 12 | `SdfRoundRect` | 3 (position, half extents, radius) |

Rules:

- destination registers are 1..31 and written once,
- source registers must have been written earlier,
- input indices must be declared,
- `Sample2D` and `SdfRoundRect` require the fragment stage,
- texture slot must be declared,
- the declared output must be the last instruction's destination.

The IR is not Intel or Adreno machine code. The portable optimizer performs
constant folding, copy propagation and dead-code elimination before execution.
The reference executor is the only tested backend. Hardware code generation is
a separate future deliverable.

## 8. Ring-3 syscall operations

The native GPU syscall is `0x1008`. Aegis3D operation selectors occupy the
first argument:

| Op | Operation | Arguments |
|---:|---|---|
| 0x20 | `QUERY_DEVICE` | `a2 = *Aegis3dDeviceInfo` |
| 0x21 | `CONTEXT_CREATE` | `a2 = feature mask`, `a3 = quota bytes` |
| 0x22 | `CONTEXT_DESTROY` | `a2 = context` |
| 0x23 | `BUFFER_ALLOC` | `a2 = context`, `a3 = size`, `a4 = usage`, `a5 = memory class`, `a6 = alignment` |
| 0x24 | `BUFFER_FREE` | `a2 = context`, `a3 = buffer` |
| 0x25 | `BUFFER_WRITE` | `a2 = context`, `a3 = buffer`, `a4 = offset`, `a5 = user source`, `a6 = length` |
| 0x26 | `BUFFER_READ` | `a2 = context`, `a3 = buffer`, `a4 = offset`, `a5 = user destination`, `a6 = length` |
| 0x27 | `SURFACE_CREATE` | `a2 = context`, `a3 = *Aegis3dSurfaceRequest` |
| 0x28 | `PIPELINE_CREATE` | `a2 = context`, `a3 = stages`, `a4 = features`, `a5 = shader checksum` |
| 0x29 | `DRAW` | `a2 = context`, `a3 = pipeline`, `a4 = vertex buffer`, `a5 = surface`, `a6 = vertex count` |
| 0x2a | `FENCE_WAIT` | `a2 = context`, `a3 = fence`, `a4 = timeout ticks` |
| 0x2b | `GET_STATS` | `a2 = *Aegis3dStats` |
| 0x2c | `GET_DIAGNOSTICS` | `a2 = destination`, `a3 = capacity`; returns written length |
| 0x2d | `PRESENT` | `a2 = context`, `a3 = surface`, `a4 = fence or 0` |

All pointers are validated user ranges. Context ownership comes from the
authenticated calling task, never from arguments. Buffer backing is kernel DMA
memory; applications access it only through bounded copy operations. The DRAW
path is limited to the software reference backend and a bounded triangle list
with the `RasterVertex` layout. It executes the validated batch synchronously
and completes its fence before returning.

`Aegis3dSurfaceRequest` is 32 bytes: `buffer`, `width`, `height`, `stride`,
`format`, `alpha`, `color_space`, `usage`.

## 9. Client transport

Rust SDK clients implement `GraphicsTransport`:

```rust
fn query_device(&mut self) -> Result<Aegis3dDeviceInfo, StatusCode>;
fn create_context(&mut self, features: u64, quota_bytes: u64) -> Result<ContextId, StatusCode>;
fn destroy_context(&mut self, context: ContextId) -> Result<(), StatusCode>;
fn allocate_buffer(&mut self, context: ContextId, desc: BufferDesc) -> Result<BufferId, StatusCode>;
fn free_buffer(&mut self, context: ContextId, buffer: BufferId) -> Result<(), StatusCode>;
fn create_surface(/* ... */) -> Result<SurfaceId, StatusCode>;
fn create_pipeline(/* ... */) -> Result<PipelineId, StatusCode>;
fn submit(&mut self, context: ContextId, commands: &[Command], timeout_ticks: u64) -> Result<FenceId, StatusCode>;
fn wait(&mut self, fence: FenceId, timeout_ticks: u64) -> Result<(), StatusCode>;
fn present(&mut self, context: ContextId, surface: SurfaceId, fence: FenceId) -> Result<(), StatusCode>;
```

`GraphicsClient<T>` provides the safe convenience layer (`open`, buffer/surface
and pipeline creation, `draw`, `submit`, `wait`, `present`, `close`).
`SyscallTransport` in the Rust SDK implements the transport over syscall
`0x1008`; `buffer_write`/`buffer_read` provide bounded upload/readback. No
application receives GPU registers or DMA addresses.

## 10. Compositor contract

`COMPOSITOR_CONTRACT_VERSION = 1`.

- `SurfaceDesc`: width, height, stride, pixel format, alpha mode, color space,
  usage.
- `DamageRect`: clipped/intersected presentation damage.
- `Frame`: sequence, surface, fence, damage, alpha mode, queue tick.
- `FrameScheduler`: double or triple buffering with bounded queued plus
  in-flight frames; completion is by fence.
- `FramePacer`: 100 Hz tick domain, refresh rate 24..480 Hz, no busy wait.
- `BlurChainDesc`: 1..6 levels, power-of-two downsample 1..4, radius/sigma,
  1..4 passes per level.
- `BackendCapabilities`: contract version, backend kind, acceleration flag,
  render-to-texture, sampling, blend, blur chain, SDF, refraction, chromatic
  dispersion, GPU VA, dedicated memory, texture/render-target limits.
- `CompositorOps`: capabilities, create/destroy surface, sample backdrop,
  blur, present.

Backend selection prefers a verified `Gpu3d`, then verified `Gpu2d`, and
otherwise uses software. Merely detected or uninitialized hardware is skipped.

## 11. Driver module contract

APDRV graphics modules use `Aegis3dDriverOps` with ABI major 1, magic
`0x41334456` ("A3DV"), and callbacks for probe, init, submit, wait, recover and
fini. The kernel passes an authenticated device handle and kernel-owned
command buffers. A driver never receives Ring-3 pointers or raw registers from
an application.

## 12. Compatibility and versioning

- `ABI_VERSION` increments only for incompatible layout/semantic changes.
- New capability bits are additive; unknown bits must be ignored.
- Unknown command opcodes are rejected, not ignored.
- A client must query the device before creating a context.
- No ABI guarantee is made for internal Rust types in `service`, `memory`, or
  backend modules.
