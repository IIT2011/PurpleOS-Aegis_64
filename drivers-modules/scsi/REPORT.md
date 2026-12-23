# Virtio-SCSI as an APDRV module

Status: **module crate created; compiles and packages unsigned. Not runtime-tested.**
No hardware verification is possible in this environment, and the task forbids
signing, so the verification tier of this driver is **T0 (unverified)** per
`docs/DRIVER_EXPANSION_PLAN.md` §5.2. Everything below was checked by source
inspection, compilation, packaging, and host-side logic tests only.

Deliverables in this directory:

- `Cargo.toml` / `Cargo.lock` / `src/lib.rs` (`aegis64-driver-scsi`, ~2,060 lines,
  `#![no_std]`, depends only on `../sdk`).
- `REPORT.md` (this file).

The packaged (unsigned) artifact used for the checks is
`/tmp/opencode/scsi.apdrv` (24,929 bytes), built with:

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/scsi --name scsi \
  --desc "Virtio-SCSI host driver (APDRV ABI v3)" \
  --vendor 0x1AF4 --device 0x1048 \
  --abi-major 3 --caps 0x87 --exports "" \
  --out /tmp/opencode/scsi.apdrv --target-dir /tmp/opencode/target-scsi
```

`--abi-major 3` is required (the script defaults to 2), `--caps 0x87` is
`CAP_DMA_COHERENT | CAP_PCI | CAP_MMIO | CAP_BLOCK`, and `--exports ""` is
correct because block devices are registered through `blk_register`, not the
ABI v2 named-export table (the header entry points are used instead).

## 1. Sources

Primary:

- `src/drivers/storage/virtio_scsi.rs` (1,737 lines): the compiled-in
  Virtio-SCSI host driver with polled SCSI disk I/O.
- `src/drivers/storage/mod.rs`: `wait_for`/`transfer_len` helpers and the
  storage dispatch.

Other SCSI code under `src/drivers/` was checked:

| File | SCSI content | Ported here? |
|---|---|---|
| `src/drivers/storage/usb.rs` | USB Bulk-Only Transport + SCSI CDBs (TEST UNIT READY, INQUIRY, READ CAPACITY(10), READ/WRITE(10)) | No. It is bound to the xHCI bulk-pipe transport; it belongs in a USB mass-storage module, not the virtio-scsi crate. |
| `src/drivers/usb.rs` | xHCI mass-storage enumeration using the same CBW/CDB helpers | No. Same reason. |
| `src/drivers/storage/atapi.rs` | SCSI CDBs delivered through ATA `PACKET` (TEST UNIT READY, REQUEST SENSE, INQUIRY, READ CAPACITY, READ(10), START STOP UNIT) | No. ATAPI transport; belongs to an ATAPI/optical module. |
| `src/drivers/storage/sd.rs` | No SCSI (SD card block device) | No. |

The CDB builders and sense parser are duplicated per transport in the kernel
today; this crate carries its own copies (`read10_cdb`, `write10_cdb`,
`parse_sense`) exactly like the compiled-in driver does. Factoring a shared
`scsi-core` module would be a cross-module change outside this task's scope.

Reference reading: `drivers-modules/virtio-blk` (APDRV ABI v3 reference),
`drivers-modules/sdk`, `docs/DRIVER_ABI.md`, `docs/DRIVER_EXPANSION_PLAN.md`,
`scripts/build_driver_apdrv.py`.

## 2. Ported functions

The port keeps the compiled-in driver's structure and logic; only the platform
glue changed (section 3). Functions ported one-for-one:

### Virtio-PCI transport
- PCI capability walk: `parse_pci_capabilities` (same algorithm as the
  compiled-in driver's use of `aegis3d::virtio_gpu::parse_pci_capabilities`)
  over a 256-byte config image read with the SDK's `pci_read_config`.
- `Transport::{new, read8/16/32_common, write8/16/32/64_common, status,
  write_status, reset, device_features, set_driver_features, notify,
  acknowledge_interrupt, read_device_config16/32}`.
- MMIO accessors with the same bounds invariant as `mmio_address`
  (`mmio_read_u8/u16/u32`, `mmio_write_u8/u16/u32`).
- BAR mapping (`map_cap`) using `dev_bar` + `mmio_map` instead of
  `pci::PciDevice` + `vmm::map_mmio_range`.

### Split virtqueues
- `Queue::{new, submit}`, `write_desc`, `configure_queue` (control queue 0,
  event queue 1, request queue 2; queue size 16 capped by the device maximum).

### SCSI encoding/parsing (pure logic)
- `build_cmd_header` (Virtio LUN encoding, tag, CDB)
- `read10_cdb`, `write10_cdb`
- `parse_sense` (fixed 0x70/0x71 and descriptor 0x72/0x73 formats)
- `parse_lun_list` (REPORT LUNS, bounds-checked)
- `read_be32`, `read_be64`, `transfer_len`

### Controller
- `VirtioScsiDevice::{new, allocate, initialize, read_config, data_slice,
  execute, command, discover, report_luns, probe_lun, test_unit_ready,
  inquiry, capacity, find_disk, find_disk_by_lun, chunk_blocks, read_disk,
  write_disk, flush_disk, release_dma}` and `Drop` (reset before freeing DMA).
- Command set: TEST UNIT READY, INQUIRY, REPORT LUNS, READ CAPACITY(10) with
  the READ CAPACITY(16) fallback, READ(10), WRITE(10), SYNCHRONIZE CACHE(10),
  with UNIT ATTENTION retry (2 attempts).
- LUN discovery: REPORT LUNS per target, falling back to TEST UNIT READY /
  INQUIRY probing, direct-access devices only, 512..4096-byte power-of-two
  blocks, 8 disks maximum.

### Block front end
- Per-disk `DiskContext` and eight static `BlockOpsV1` tables
  (`vscsi0`..`vscsi7`), `disk_read/write/flush/block_size/total_blocks/
  quiesce/release`, registered through `blk_register`.

### Module lifecycle
- `driver_probe(handle)`, `driver_init()`, `driver_fini()`,
  `apdrv_remove`, `apdrv_suspend`, `apdrv_resume`, `apdrv_shutdown`.
- `apdrv_module!` metadata: match `1AF4:1048` (modern) and `1AF4:1004`
  (transitional), caps `CAP_PCI | CAP_MMIO | CAP_DMA_COHERENT | CAP_BLOCK`.
  No PCI IDs were invented; both come from the compiled-in driver.
- `apdrv_handoff` is **not** implemented (no handoff ABI is available).

## 3. Deliberate differences from the compiled-in driver

| Compiled-in | Module | Why |
|---|---|---|
| `Spinlock<Option<VirtioScsiDevice>>` | `AtomicBool` spin lock + `static mut Option<...>` | No kernel spinlock in the SDK; same pattern as `virtio-blk`. |
| `wait_for` / `wait_for_ms` on the LAPIC timer | `IO_SPIN_LIMIT` (200M) spin bound per request; 100k polls for reset | No timer import exists. Semantics are bounded polling, but the wall-clock bound is not 30 s. |
| `serial::print/print_u64/println` | `log` / `log_u64` | SDK logging. |
| `Box::leak(Box::new(ScsiDisk))`, `format!`, `String` names | static `BlockOpsV1` tables and `DiskContext` array | No allocator in the module. |
| `purple_detect::register(...)` | log lines only | No PurpleDetect import. |
| `BlockDevice` trait objects | `BlockOpsV1` vtable + `ctx` | The ABI v3 block surface. |
| `pci::PciDevice`, `vmm::map_mmio_range`, `dma::alloc_coherent` | `dev_*` handle accessors, `mmio_map`, `dma_alloc/free` | SDK imports. |
| `find_controller()` + `init()` called from `main.rs` | `driver_probe(handle)` from the APDRV loader match table | The loader owns discovery. |
| n/a | probe declines a controller whose status has `DRIVER_OK` | Prevents double-driving a controller the boot core already owns (see section 5). |

One implementation constraint shaped the code: the APDRV loader can only
resolve the imports in its ksym allowlist, so the object must not reference
`core` panic machinery. All slice indexing uses `get`/`get_mut` or raw-pointer
arithmetic, `% size` became `& (size - 1)` (queue sizes are powers of two),
`/ block_size` became `checked_div`, and `chunk_blocks` counts by subtraction.
The packaged module's imports are exactly:
`dev_get_bar, dev_get_id, dev_get_loc, dma_alloc_coherent, dma_free_coherent,
blk_register, blk_unregister, log_str, memcpy, memset, mmio_map_range,
pci_enable_bus_mastering, pci_read_config, pci_write_config` (14 imports, all
allowlisted; 302 relocations).

## 4. Kernel services the module needs

| Import | Capability | Use |
|---|---|---|
| `dev_get_id`, `dev_get_loc`, `dev_get_bar` | `CAP_PCI` | Identify the controller, packed PCI location, BAR addresses for mapping. |
| `pci_read_config`, `pci_write_config`, `pci_enable_bus_mastering` | `CAP_PCI` | Capability walk, bus-master enable/disable. |
| `mmio_map_range` | `CAP_MMIO` | Map the common/notify/ISR/device configuration regions. |
| `dma_alloc_coherent`, `dma_free_coherent` | `CAP_DMA_COHERENT` | Virtqueue rings, request/response pages and the 64 KiB SCSI bounce buffer. |
| `blk_register`, `blk_unregister` | `CAP_BLOCK` | Expose one block device per discovered SCSI disk. |
| `log_str` | — | Diagnostics. |
| `memcpy`, `memset` | — | Compiler-rt surface emitted by the compiler. |

Not needed: `irq_*` (the driver is polled and acknowledges the ISR by reading
it), `dma_map`/`dma_unmap` (coherent allocations are already device-addressable
and no IOMMU domain is requested), `request_firmware`/`release_firmware`.

## 5. What must remain in the kernel boot core

**The polled read-only virtio-SCSI mount path must stay in the kernel boot
core.** The reasons are structural, not a temporary porting gap:

1. Boot order: `src/main.rs` calls `drivers::storage::virtio_scsi::init()` during
   storage setup, *before* AegisFS is mounted and long before the APDRV loader
   runs (`kernel::ksym::init()` and driver loading come later). A module lives
   on `/System/Drivers` inside the filesystem that this path mounts, so it
   cannot be the path that mounts it.
2. No storage handoff ABI exists yet. `docs/DRIVER_EXPANSION_PLAN.md` §3.3
   describes quiesce → drain → `ops_handoff` → atomic repoint → release, but
   the ksym surface has no handoff entry and `BlockOpsV1` has no ownership
   transfer operation. `apdrv_handoff` is absent from this module.
3. The current compiled-in driver registers full read/write block devices and
   keeps its controller in `VIRTIO_SCSI`; a module probing the same controller
   would double-drive the hardware. This module therefore **declines** any
   controller whose device status already has `DRIVER_OK` and leaves bus
   mastering untouched. (No boot-core storage unit currently calls
   `driver_model::set_boot_core`, so `APDRV_PROBE_TAKEOVER` is not reachable
   for this device today either.)

Once handoff exists, the boot core should shrink to the mount-time read-only
path described in the plan (§3.1), the controller should be flagged
`boot_core`/`replaceable`, and this module can take it over after mount. Until
then the boot core is the owner whenever it initialized successfully, and this
module serves additional controllers or a controller the boot core failed to
bring up.

## 6. Gaps and handoff needs

- **Handoff**: kernel-side `set_boot_core` marking for the virtio-scsi device,
  a takeover-capable match/probe (`APDRV_PROBE_TAKEOVER` + metadata flag),
  `apdrv_handoff(handle)` export here, and a kernel sequence that quiesces the
  boot-core block ops, drains in-flight I/O, and repoints the registry entry.
  The module already implements `remove`/`suspend`/`resume`/`shutdown` hooks and
  a `quiesce` block callback to make that transition possible.
- **Timer**: no kernel timer import; request waits are spin-count bounded
  instead of the compiled-in driver's 30 s APIC-timer deadline. A `timer_now`
  or `pit_get_ticks` import would let the module keep the original deadline.
- **IRQ**: polled only (no MSI/MSI-X), same as the compiled-in driver. The
  event queue is configured but left empty because hotplug/change features are
  not negotiated.
- **Preemption**: the local atomic lock (like virtio-blk's) does not mask
  interrupts; a preempted holder can make another CPU spin. Accepted in the
  reference module, noted here.
- **Limits**: one controller instance, 8 disks, static names `vscsi0`..`vscsi7`,
  no PurpleDetect inventory entry.
- **No SCSI passthrough** (SG_IO-style) export; only block read/write/flush.
- **Packaging**: the crate is not wired into `scripts/build_apdrv.py` or a
  Storage bundle entry because that would edit shared files outside this
  task's scope. The `scsi` fixture in the existing Storage bundle is a
  synthetic stub and is unrelated to this crate.
- **Runtime unload**: the kernel still does not provide safe unload for bound
  drivers; `driver_fini`/`apdrv_remove` here reset the device and unregister
  block devices, but boot-time load is the supported lifecycle.

## 7. Verification performed

1. **Compile** (`x86_64-unknown-none`, same flags as the packaging script):

   ```bash
   RUSTFLAGS="-C relocation-model=static -C code-model=small -C panic=abort \
     -C debuginfo=0 -C codegen-units=1" \
   CARGO_TARGET_DIR=/tmp/opencode/target-scsi \
   cargo build --manifest-path drivers-modules/scsi/Cargo.toml \
     --target x86_64-unknown-none --release
   ```

   Result: success, no warnings.

2. **Package** with the command in the header. Result:
   `/tmp/opencode/scsi.apdrv`, 24,929 bytes, text 14,981 B, rodata 2,300 B,
   data 808 B, bss 193 B, 14 allowlisted imports, 302 relocations, 0 exports.
   Parsed container: `APDRV100` v3, ABI major 3, caps `0x87`, metadata magic
   `APM3` v3 size 64, match table with 2 entries (`1AF4:1048`, `1AF4:1004`),
   lifecycle offsets for remove/suspend/resume/shutdown present, handoff
   absent. No signing key was used (unsigned artifact).

3. **Host-side logic tests**: the pure helpers (`build_cmd_header`,
   `read10_cdb`, `write10_cdb`, `parse_sense`, `parse_lun_list`, `chunk_blocks`)
   were extracted verbatim from `src/lib.rs` into a host harness
   (`/tmp/opencode/scsi_logic_test.rs`, generator
   `/tmp/opencode/extract_tests.py`) and the compiled-in driver's own seven
   unit-test cases were run, plus zero/oversized block-size edge cases.
   Result: `all scsi logic checks passed`.

4. **Not verified**: QEMU boot and real hardware. A boot test needs a
   Creator-signed image, and signing is explicitly out of scope here. No
   hardware is available. The driver is T0.

Recommended next verification steps (when signing/hardware are available):

- Sign the module in the approved workflow, add it to the Storage bundle, and
  boot QEMU with `-device virtio-scsi-pci,disable-legacy=on` plus a disk.
  Expected serial evidence: the `VSCSI:` discovery lines with target/LUN/
  block counts, `VSCSI: registered block device index=...`, and a
  `BlockDev: Registered 'vscsi0'` line from the kernel.
- Negative test: boot with the compiled-in virtio-scsi path owning the
  controller and confirm the module logs the decline and does not reset it.
- Exercise read, write and SYNCHRONIZE CACHE through the registered block
  device (e.g. filesystem mount/write/unmount) and confirm data integrity.
- Multi-disk / multi-LUN configuration, then the handoff tests once the
  handoff ABI lands.
