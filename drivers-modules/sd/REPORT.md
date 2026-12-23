# SD/SDHCI driver module (`drivers-modules/sd/`)

APDRV ABI v3 port of the compiled-in SD stack:

- `src/drivers/storage/sdhci.rs` (751 lines) — SDHCI host controller + SD card.
- `src/drivers/storage/sd.rs` (62 lines) — `SdCardDevice` adapter.
- `src/drivers/storage/mod.rs` helpers used by SDHCI (`map_bar`,
  `transfer_len`, `wait_for`, `wait_for_ms`).

Target: `x86_64-unknown-none`, crate `aegis64-driver-sd`, package name `sd`.
Caps declared: `CAP_PCI | CAP_MMIO | CAP_BLOCK` (0x86). Exports: none
(the block device is handed to the kernel through `blk_register`).

Status: **compile/package verified only (T0, unverified on hardware/QEMU).**
No signing key is available in this environment and no SD hardware exists,
so the module has not been loaded or exercised.

---

## 1. Files

| File | Contents |
|---|---|
| `Cargo.toml` | Standalone no_std rlib crate depending on `../sdk`. |
| `src/lib.rs` | Full SDHCI/SD port + `BlockOpsV1` table + APDRV entry points. |
| `REPORT.md` | This document. |

No file outside this directory was created or modified.

## 2. Ported functions

Kernel item → module item. Every SDHCI register sequence, command
argument, flag, timeout and CSD field is carried over verbatim; only the
error type (`&'static str` instead of `Result` + `format!`) and the
underlying services changed.

| Kernel (`src/drivers/storage/sdhci.rs`) | Module (`src/lib.rs`) | Notes |
|---|---|---|
| `read8/16/32`, `write8/16/32` | same names over SDK `Mmio` | Register helpers |
| `Response`, `Response::word0` | same | |
| `base_clock_hz` | same | Capability/version clock decode |
| `check_status` | same | R1 error mask |
| `parse_csd` | same | SDHC/SDXC and standard-capacity CSD |
| `SdhciController::reset_controller` | same | Reset, timeout, IRQ masking, power, 74-clock delay |
| `set_clock` | same | Divider math incl. SDHCI 2.0 power-of-two rule |
| `clear_status`, `reset_lines` | same | |
| `wait_idle`, `wait_dat_idle` | same | |
| `command`, `try_command` | same | CMD0/2/3/7/8/9/13/16/17/18/24/25/41/55 |
| `init_card` | same | OCR negotiation, RCA, capacity checks, 25 MHz switch |
| `wait_ready` | same | CMD13 `READY_FOR_DATA` poll (also flush) |
| `card_address` | same | Byte vs block addressing |
| `prepare_data`, `wait_buffer`, `finish_transfer` | same | PIO data phase, auto CMD12 status |
| `read_transfer`, `write_transfer` | same | 512-byte block PIO via `BUFFER_DATA` |
| `init()` PCI scan | match table + `driver_probe` | See §3 |
| `is_sdhci(device)` | probe ID re-check | `1b36:0007` or class 08/05 |
| `probe(device)` | `driver_probe(handle)` | BAR0 map, controller bring-up, `blk_register` |
| `map_bar` (`storage/mod.rs`) | `dev_bar(handle, 0)` + `mmio_map` | 64-bit BAR resolved by kernel `dev_get_bar` |
| `transfer_len` (`storage/mod.rs`) | inlined in `blk_read`/`blk_write` | Same bounds/overflow checks, `-2` on failure |
| `wait_for`, `wait_for_ms` (`storage/mod.rs`) | `wait_for`, `delay_ms` | LAPIC timer replaced by bounded spins — see §4 |
| `BlockDevice::name` | `BlockOpsV1::name` (`sd0`…`sd3`) | Fixed static names, no `String`/`format!` |
| `BlockDevice::block_size` | `blk_block_size` | 512 |
| `BlockDevice::total_blocks` | `blk_total_blocks` | Locked read of capacity |
| `BlockDevice::category` | `BlockOpsV1::category` | 4 = SDHC, 3 = SDXC table chosen at registration |
| `BlockDevice::read_blocks` | `blk_read` | Chunks of ≤128 blocks, same as kernel |
| `BlockDevice::write_blocks` | `blk_write` | Chunks of ≤128 blocks |
| `BlockDevice::flush` | `blk_flush` | CMD13 poll |
| `BlockDevice::flush_is_durable` | implied by `flush: Some(...)` | Kernel `ModuleBlock` treats a present flush callback as durable |
| `purple_detect::register` | dropped | Not available to modules; the kernel device model records the binding |
| `SdCardDevice` (`sd.rs`) | subsumed by `BlockOpsV1` | `sd.rs` is only a registry adapter; its category mapping is kept, its always-error I/O stub is not meaningful for the real controller |

New module-only code (not in the kernel driver): `power_off`, `blk_quiesce`,
`blk_release`, slot allocation, APDRV lifecycle entry points.

## 3. Kernel services

### Used by the module (from the ABI ksym table)

| Import | Used for |
|---|---|
| `dev_get_id`, `dev_get_loc`, `dev_get_bar` | Device identity, PCI location, BAR0 resolution |
| `pci_enable_bus_mastering` | Mirror the kernel driver (`pci::enable_bus_mastering`) |
| `mmio_map_range` | Map the 256-byte SDHCI register window |
| `blk_register`, `blk_unregister` | Publish/retract the `BlockOpsV1` device |
| `log_str` | Diagnostics (replaces `serial::print/println`) |
| `memcpy`/`memset` | Compiler-rt surface if the compiler emits them (not referenced in the current build) |

Not used but available: coherent DMA (PIO only, as in the kernel), IRQ/MSI
(polled), firmware, `pci_read/write_config` (BAR comes from `dev_get_bar`).

### Required by the kernel driver but not available to modules

| Kernel service | Consequence in the module |
|---|---|
| LAPIC timer (`drivers::apic`) for `wait_for`/`wait_for_ms` | Replaced by bounded spin budgets (`POLL_SPINS`, `DELAY_1MS_SPINS`). Timings (74 clocks, 1 ms OCR/CMD13 gaps) are approximate, not calibrated. `pit_get_ticks` exists in the kernel ksym table but is **not** in the driver ABI import allowlist or the SDK, so the module cannot import it. |
| Heap allocator (`Box`, `String`, `format!`) | Fixed `static mut` array of 4 controllers; static names. |
| `BlockDevice` trait object registry | `BlockOpsV1` + `blk_register` (the intended ABI v3 replacement). |
| `purple_detect` inventory | Dropped; binding is visible through the kernel device model. |
| Direct PCI scan (`pci::for_each_device`) | APDRV match table (2 entries) + `driver_probe(handle)`. |

## 4. What must remain in the kernel boot core

If the system boots **from SD**, the kernel must reach `/System/Drivers`
before any module can load, so a minimal polled SD mount path must stay
compiled in (the plan's boot-core allowlist does not list SDHCI yet;
today the full `sdhci.rs` is compiled in and runs before the APDRV
loader):

- PCI locate SDHCI (`1b36:0007` or class 08/05), map BAR0.
- Controller reset, power, 400 kHz init clock, ≥74-clock delay.
- Card init: CMD0/8/55/41/2/3/9/7/16/13, CSD capacity parse.
- **Read-only** PIO block reads: CMD17 single-block and CMD18 multi-block
  with auto CMD12. No writes, no CMD24/25, no high-speed clock switch.
- Enough of the block registry/AegisFS path to mount root read-only.

Everything else (writes, 25 MHz transfer clock, multi-card, flush,
hotplug) belongs in this module. Until the module is signed, QEMU/HIL
verified and a handoff exists, the compiled-in `sdhci.rs` must stay: the
module cannot be the only SD path without bricking SD-rooted systems.

## 5. Gaps and handoff needs

1. **Timer.** No clock service in the driver ABI. Either add a
   `pit_get_ticks`/delay import to the ksym driver contract and SDK, or
   accept spin-budget timeouts. Needed before claiming reliable timeouts
   or correct 1 ms/74-clock delays.
2. **Boot-core takeover.** `driver_model::DeviceRecord::boot_core` is
   never set for SDHCI (the compiled-in driver registers a block device,
   not a boot-core-owned device record). For handoff the boot core must
   mark the SDHCI handle, the module must declare
   `APDRV_META_FLAG_TAKEOVER`, implement `apdrv_handoff`, and the module
   match entry must outrank the boot path. Currently `flags: 0`.
3. **Hotplug / card detect.** The kernel driver has no card-detect IRQ or
   removal handling, and the driver model has no SD hotplug events. A
   card inserted after boot is not picked up (probe runs once).
4. **Multi-instance limits.** Four static controller slots (`sd0`–`sd3`);
   more SDHCI hosts are rejected with `-12`. Names/canonical paths are
   assigned by the kernel block registry from the category field.
5. **Runtime unload.** `driver_fini`/`apdrv_remove` unregister the block
   device and power the slot down, but the APDRV unload path is not
   quiesced end-to-end (same documented limitation as the other modules).
6. **`sd.rs`.** It is a placeholder adapter (returns `BLOCK_DEV_ERR_IO`
   for any non-zero I/O). There is no separate SD protocol logic in it to
   port; only its storage-category/path role is preserved.
7. **No hardware/QEMU verification.** Loading requires a Creator-signed
   image; no key is available here, and no SD device is attached.

## 6. Verification

Performed (compile/package only):

```bash
cargo build --manifest-path drivers-modules/sd/Cargo.toml \
  --target x86_64-unknown-none --release \
  (RUSTFLAGS="-C relocation-model=static -C code-model=small -C panic=abort
   -C debuginfo=0 -C codegen-units=1", CARGO_TARGET_DIR=/tmp/opencode/target-sd)
# Finished release profile, no warnings.

python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/sd --name sd \
  --desc "SDHCI SD/SDHC/SDXC host controller (module)" \
  --vendor 0x0000 --device 0x0000 \
  --abi-major 3 --caps 0x86 --exports "" \
  --out /tmp/opencode/sd.apdrv --target-dir /tmp/opencode/target-sd
# [OK] /tmp/opencode/sd.apdrv (14238 bytes) text=7136 rodata=1650
#      data=192 bss=1 imports=[blk_unregister, dev_get_id, dev_get_loc,
#      dev_get_bar, log_str, mmio_map_range, pci_enable_bus_mastering,
#      blk_register] relocs=235 exports=[]
```

Package inspection (unsigned): `APDRV100` v3 `AEGISMOD`, ABI major 3,
caps 0x86, metadata magic `APM3` v3 size 64, 2 match entries
(`1b36:0007` exact and PCI class 08/05), entries `init`/`fini`/`probe`
inside text, zero exports.

Not verified (needs signing key / hardware):

1. Loader acceptance (signature, relocation, W^X mapping) in a booted
   kernel.
2. Probe against QEMU `sdhci-pci` plus an SD image, e.g.
   `qemu-system-x86_64 ... -device sdhci-pci -drive if=sd,file=sd.img,format=raw`
   with a signed module, checking the `SDHCI: SD card ready` log,
   `blk_register` success and a sector-0 read.
3. Write, flush, multi-block (>128) and error-path tests.
4. Real hardware (HIL) for card detect, SDHC and SDXC media.

Do not treat this module as supported storage until 2–4 produce evidence.
