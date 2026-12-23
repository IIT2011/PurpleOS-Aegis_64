# NVMe APDRV module port report

Source: `src/drivers/storage/nvme.rs` (compiled-in polled NVMe driver)
Target: `drivers-modules/nvme/` (APDRV ABI v3 module, `aegis64-driver-nvme`)

Status: **compiles and packages** as an unsigned ABI v3 APDRV image.
Runtime verification: **none** (no QEMU boot, no hardware). Per
`docs/DRIVER_EXPANSION_PLAN.md` §5.2 this is Tier **T0 - Unverified**.

## 0. Files

| File | Contents |
|---|---|
| `Cargo.toml` | Standalone no_std rlib crate depending on `../sdk`. |
| `src/lib.rs` | NVMe port, `BlockOpsV1` table, APDRV entry points. |
| `REPORT.md` | This document. |

No file outside this directory was created or modified; build artifacts
and the packaged image live under `/tmp/opencode/`.

## 1. Ported functionality

| Kernel (`src/drivers/storage/nvme.rs`) | Module (`drivers-modules/nvme/src/lib.rs`) | Notes |
|---|---|---|
| `probe(&pci::PciDevice)` | `driver_probe(handle: u32)` | PCI class triple `01/08/02` checked through `dev_get_id`, exactly the condition `src/kernel/storage.rs` uses; BAR0 through `dev_get_bar`; `map_bar` replaced by `mmio_map_range`; `pci::enable_bus_mastering` replaced by the SDK wrapper. |
| `NvmeController` | `Dev` | Single global instance (`static mut DEV`), same as `virtio-blk`. |
| `NvmeController::init` | `init_controller` | AQA/ASQ/ACQ, `CC` enable, ready wait, Identify namespace list (CNS=2), Identify namespace (CNS=0) geometry/format parsing, Set Features `NUMBER_OF_QUEUES`, Create CQ, Create SQ. Logic and constants preserved. |
| `NvmeController::submit` | `submit_io` | PRP1 = 4 KiB buffer, CDW10/11 = LBA, CDW12 = NLB-1; same `healthy` fail-stop. |
| `NvmeController::buffer` | `Dev::buffer` | Fifth DMA page. |
| `Queue` / `Queue::new` | `Queue` / `Queue::new` | Admin SQ page 0, admin CQ page 1, I/O SQ page 2, I/O CQ page 3. |
| `Queue::submit` | `Queue::submit` | Same doorbell math, phase-bit poll, CID/SQID/SQHD completion checks, head/tail advance, CQ doorbell. Two changes: ring wrap uses a conditional instead of `%` (a runtime divisor pulls the core division-by-zero panic into the module), and the completion wait is a bounded spin budget. |
| `command(...)` | `command(...)` | Identical 16-dword builder. |
| `read_blocks` | `blk_read` | `BlockOpsV1.read`; same `transfer_len` bounds check and 4 KiB chunking. |
| `write_blocks` | `blk_write` | `BlockOpsV1.write`; same chunking. |
| `flush` | `blk_flush` | `BlockOpsV1.flush` (NVMe IO Flush, opcode 0), so the kernel wrapper reports `flush_is_durable() == true`. |
| `block_size` | `blk_block_size` | |
| `total_blocks` | `blk_total_blocks` | |
| `category() -> Ssd` | `BlockOpsV1.category = 0` | 0 = Ssd in `src/drivers/block_dev.rs`. |
| `block_dev::register(Box::leak(Box::new(controller)))` | `block_register(&BLK_OPS, null)` | The ops table carries the static name `nvme0`; `ctx` is null because the module has one global controller. |
| `read_reg` / `write_reg` / `write_addr` / `transfer_len` | same names | Verbatim ports. |
| `dma::alloc_coherent` / `free_coherent` | `dma_alloc` / `dma_free` | Same kernel service underneath (`dma_alloc_coherent` in `src/kernel/ksym.rs`). |
| `wait_for` / `wait_for_ms` (APIC timer) | `wait_csts` | The APDRV import surface has no timer (`pit_get_ticks` exists in ksym but is not in the driver import allowlist). Bounded spin budgets replace the time deadlines: `RESET_SPINS`, `READY_SPINS`, `IO_SPINS`. |
| `pci::enable_bus_mastering` | `enable_bus_mastering(loc)` | |

Not ported (not expressible in a module):

- The Rust `BlockDevice` trait object and `Box`/`String` allocation for the
  device name. `BlockOpsV1` is the ABI replacement; the name is the static
  `nvme0` and the registry assigns the canonical `/ssd/ssdN` path.
- `block_dev::has_capacity()` pre-check: `blk_register` fails instead and
  probe returns an error.

Added by the port (not in the kernel driver): a one-block LBA 0 smoke read
before registration, `quiesce`/`release` block-op callbacks that disable the
controller before DMA is freed, `driver_fini`/`apdrv_remove` that unregister
the block device, and lifecycle stubs (`apdrv_suspend`/`resume`/`shutdown`,
returning 0 like the other APDRV modules).

## 2. Required kernel services (as packaged)

Declared capabilities: `CAP_PCI | CAP_MMIO | CAP_DMA_COHERENT | CAP_BLOCK`
(header caps `0x87`).

| Import | Capability | Use |
|---|---|---|
| `dev_get_loc`, `dev_get_id`, `dev_get_bar` | PCI | Class check, bus/slot/func for bus mastering, BAR0 MMIO address |
| `pci_enable_bus_mastering` | PCI | DMA ownership |
| `mmio_map_range` | MMIO | Identity-map BAR0 registers and doorbells |
| `dma_alloc_coherent`, `dma_free_coherent` | DMA_COHERENT | 5 contiguous pages: admin SQ/CQ, I/O SQ/CQ, data buffer |
| `blk_register`, `blk_unregister` | BLOCK | Publish/detach the block device |
| `log_str` | - | Diagnostics |
| `memcpy` | - | Emitted for `copy_nonoverlapping` data moves |

No IRQ, firmware, DMA-map or port-I/O imports are used. The driver is polled,
like the kernel original; MSI-X is available in the SDK but unused.

## 3. What must remain in the kernel boot core

The compiled-in NVMe path stays the **root-mount path** and cannot be replaced
by this module yet:

1. The system volume must be mounted before modules can be loaded from
   `/System/Drivers`; the APDRV loader runs after `storage::init()`. The
   boot NVMe path is therefore live before any module probes.
2. There is no storage handoff in the kernel. `driver_model::set_boot_core` is
   never called, and the block registry cannot repoint an entry from the
   boot-core driver to a module ops table.
3. Consequently the module **declines a controller that is already enabled**
   (`CC.EN` or `CSTS.READY` set) instead of resetting it. Resetting a live
   controller would destroy the mounted root. On the current kernel this means
   the module does not bind to the root NVMe controller; it can only bring up a
   controller the boot core did not claim.

The boot core must keep, per `DRIVER_EXPANSION_PLAN.md` §3.1: BAR mapping,
admin queue, one I/O queue pair, first active namespace identification, and
polled 4 KiB reads - i.e. the read-only mount path (`src/kernel/storage.rs`
already wraps the boot disk in a read-only `BlockDevice` view). It is not a
driver in the Option-A sense, it is boot machinery.

## 4. Missing handoff pieces

For the module to take over NVMe from the boot core (plan §3.3), the kernel
needs changes that are out of scope here:

1. **Mark boot-core devices.** `set_boot_core(handle, true)` is never called
   (`driver_model::DeviceRecord::boot_core` defaults to false), so
   `APDRV_PROBE_TAKEOVER` can never succeed today.
2. **Repointable block registry.** `BlockDevRegistry` stores
   `&'static mut dyn BlockDevice` plus `module_ops`; there is no atomic
   "swap owner/ops" operation for handoff (plan §3.3 step 3).
3. **Boot-core quiesce/release.** The compiled-in `NvmeController` has no
   quiesce/drain/release callbacks, and no core-side `BlockOpsV1` exists.
4. **Takeover protocol wiring.** The module would return `PROBE_TAKEOVER`,
   set the metadata `TAKEOVER` flag, and export `apdrv_handoff`. This module
   intentionally exports no `apdrv_handoff` (metadata offset `u32::MAX`)
   because it could not safely re-initialize the controller while the old
   block device is still registered.
5. **In-flight I/O drain** before the controller is reset.
6. **Boot-core ownership visibility.** `dev_get_*` does not expose
   `boot_core`/`replaceable`, so a module cannot know whether a handle is
   eligible for takeover; only the kernel decides that.
7. Optional: MSI-X completion (`irq_alloc_msix`/`irq_register` exist in the
   SDK) and IOMMU-backed DMA (`dma_map`/`dma_unmap`). The port is polled and
   assumes the kernel's identity-mapped coherent DMA, like the kernel driver.

## 5. Known limitations of the port

- Timeouts are spin budgets, not time: they are not calibrated against
  `CAP.TO` and may time out early or late on slow hardware.
- One controller per module instance (global state), queue depth capped at
  64, one outstanding command, one PRP (max 4 KiB per command).
- First active namespace only; namespaces with metadata (`MS != 0`) or
  protection information are rejected, LBA sizes 512-4096 only.
- Controller waits use `CSTS.FATAL`; no AER/recovery, no rescan.
- Power lifecycle ops are stubs (same as `virtio-blk`).
- Assumes identity-mapped DMA, so PRP/ASQ/ACQ use the CPU pointer.

## 6. Verification performed

Environment: aarch64 host cross-building the `x86_64-unknown-none` target.

1. Build (also run by the packager):

   ```
   RUSTFLAGS="-C relocation-model=static -C code-model=small -C panic=abort -C debuginfo=0 -C codegen-units=1" \
   CARGO_TARGET_DIR=/tmp/opencode/target-nvme \
   cargo build --manifest-path drivers-modules/nvme/Cargo.toml --target x86_64-unknown-none --release
   ```

   Result: `Finished release profile` - no warnings, no errors.

2. Package (unsigned; no signing key used or touched):

   ```
   python3 scripts/build_driver_apdrv.py --crate-dir drivers-modules/nvme \
     --name nvme --desc "NVMe block driver (module)" \
     --vendor 0x0000 --device 0x0000 \
     --abi-major 3 --caps 0x87 --exports "" \
     --out /tmp/opencode/nvme.apdrv --target-dir /tmp/opencode/target-nvme
   ```

   `--abi-major 3` is required for the SDK metadata descriptor; `--caps 0x87`
   declares PCI|MMIO|DMA_COHERENT|BLOCK; `--exports ""` because the module
   exports no net symbols. Header target IDs stay `0x0000:0x0000` - no PCI
   vendor/device ID is claimed. Binding is by the standard NVMe class triple
   in the match table, not by invented IDs.

   Result: `[OK] /tmp/opencode/nvme.apdrv (12830 bytes) text=7214
   rodata=1000 data=96 bss=1 imports=['dma_free_coherent', 'log_str',
   'blk_unregister', 'dev_get_id', 'dev_get_loc', 'dev_get_bar',
   'mmio_map_range', 'pci_enable_bus_mastering', 'dma_alloc_coherent',
   'blk_register', 'memcpy'] relocs=192 exports=[]`
   (`sha256 ff81671224572bacf66243a892163bd39f566ef03f7d9ab427cecdae98f1c9a8`).

3. Header/metadata inspection (parsed the packaged image):

   - magic `APDRV100`, container version 3, type `AEGISMOD`, name `nvme`
   - ABI major **3**, caps **0x87**, target **0000:0000**
   - `ApdrvMetaV3`: magic `APM3`, version 3, size 64, `caps_hi` 0,
     match table at rodata offset 64 with 1 entry
   - match entry: bus 1 (PCI), flags `0x38`
     (CLASS|SUBCLASS|PROG_IF), vendor/device 0, class `0x01`,
     subclass `0x08`, prog_if `0x02`
   - lifecycle ops patched for remove/suspend/resume/shutdown; handoff
     absent (`0xFFFFFFFF`)

Not verified: loading, binding, namespace identify, or any I/O. Those need a
signed image and QEMU/hardware, which this task excludes. Do not present the
module as working storage until a QEMU NVMe boot proves it.
