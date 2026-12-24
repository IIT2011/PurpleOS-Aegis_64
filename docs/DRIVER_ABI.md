# APDRV Driver ABI — dynamically loadable hardware drivers

Status: implemented 2026-12-15. Kernel contains the loader, device
discovery, and trust enforcement; hardware-specific implementations
are independent APDRV modules staged on AegisFS and loaded at boot.
No kernel rebuild is required to add, update, or remove a driver
module (kernel rebuilds are only for kernel/ABI/framework changes).

## Module lifecycle

1. Boot: `apdrv::init()` → `load_matching_drivers()` performs
   **data-driven discovery**: it lists `/System/Drivers/` and loads
   every staged `*.apdrvb` bundle and legacy standalone `*.apdrv`
   file, in name order. There is no compiled-in bundle table — a new
   driver or category needs only a restaged image, never a kernel
   rebuild. (The former static `APDRV_BUNDLE` walk is retired.)
2. Files are dispatched by magic (`load_driver_image`): `APDRVB01`
   bundles verify bundle-then-members; standalone images go through
   the APDRV v3 pipeline; the legacy `APDRVGPU` concatenation magic
   is rejected with a "use GPU.apdrvb" diagnostic.
3. `read_driver_file` reads each file from the system volume
   (size-capped: bundles ≤ 4 MiB, standalone `.apdrv` ≤ 1 MiB) and
   hands the exact bytes to the verified loader.
4. `load_binary()` validates and loads (below); on success the module
   is registered `Running` and its `entry_init` has run (init failure
   unregisters and frees the module).
5. After all bundles, `probe_pci_device()` runs for every discovered
   PCI device in **specificity order** (exact vendor+device >
   partial > wildcard; registry order within a tier, falling through
   tiers on probe failure): matching modules' `entry_probe(vendor,
   device)` is called; returning 0 binds the device
   (`bound_devices += 1`) and stops — a wildcard fixture can no longer
   claim a device a specific driver implements.
6. Runtime load/unload: shell `insmod <name>` (by path/name under
   `/System/Drivers/`) and `unload_module(name)` (runs `entry_fini`,
   frees pages) exist, but **runtime unload is not yet safe** for
   drivers holding interrupts/DMA/references — do not rely on it;
   boot-time loading is the supported path.

## APDRV v3 container (unchanged format, ABI in `reserved`)

Header (240 B, `src/kernel/apdrv.rs` / `scripts/build_apdrv.py`):
magic `APDRV100`, version 3, type `AEGISMOD`, name/description/author,
text/rodata/data/bss sections, reloc + import + export tables,
entry offsets (`init`/`fini`/`probe`/`ioctl`, `u32::MAX` = absent),
target vendor/device, flags (`ENFORCE_WX` required, `AUTO_PROBE`),
CRC-32 at offset 232, and **`reserved` = ABI major (low 16 bits) |
capability mask (high 16 bits)**.

Verification order in `load_binary` (fail-closed, first failure wins):
magic/version/type → header size → **ABI major check** → capability
check → AegisDetect signature (`verify_driver`, RSA-2048 over payload,
512-char hex tail) → CRC-32 → section/table bounds + overlap →
entry-within-text → W^X page mapping → relocations (bounds-checked;
imports resolved by name via the ksym table, unknown import rejects)
→ registration → `entry_init` (nonzero rejects).

### ABI versions

| Major | Meaning |
|---|---|
| 0 | Legacy fixture ABI: init/probe/ioctl + ksym imports only. Still accepted for the fixture modules in `build/drivers_apdrv/`; retirement is tracked residual work. |
| 2 | Capabilities + named exports (below). |
| 3 | Current: ABI v2 plus a mandatory `.rodata` metadata descriptor at offset 0, a device match table, device handles, IRQ/MSI, DMA mapping, signed firmware, block-device vtables, and lifecycle ops. Built with `drivers-modules/sdk`. Unknown majors are rejected: `"Incompatible driver ABI version"`. |

ABI v3 metadata (`ApdrvMetaV3`, 64 bytes at `.rodata` offset 0,
emitted by the SDK's `apdrv_module!` macro and completed by
`scripts/build_driver_apdrv.py`): `magic` `APM3`, `version` 3,
`size` 64, `caps_hi` (must be 0), `match_off`/`match_count`, the five
lifecycle text offsets (`u32::MAX` = absent), and `flags`
(bit0 hotplug, bit1 takeover). Match entries (`ApdrvMatchV3`, 24
bytes) carry `bus` (`u32`; 1 = PCI), `flags` (`any`, `vendor`, `device`,
`class`, `subclass`, `prog_if`, `acpi_hid`), IDs and class fields.
The loader validates the descriptor, the match table bounds and every
entry, and every lifecycle offset before allocating module memory.

Capability bits (module-declared requirements): `1`=DMA_COHERENT,
`2`=PCI, `4`=MMIO, `8`=NET_EXPORTS, `16`=IRQ, `32`=DMA_MAP,
`64`=FIRMWARE, `128`=BLOCK; bits 8–15 are defined
(FS/INPUT/AUDIO/DISPLAY/USB/POWER/WIRELESS/ACCEL) but not yet accepted.
Kernel rejects unknown bits: `"Unsupported driver capabilities"`.

### Relocations

Types: `64`, `32`, `PC32`, `PLT32` against section symbols
(`SEC_TEXT/RODATA/DATA/BSS/MODULE`), defined symbols, or imports
(by index into the import table, resolved via `ksym::lookup`).
GOTPCREL is synthesized by the packager (GOT slot in `.data` +
PC32 to the slot + ABS64 fill), so modules must be compiled
non-GOT (static relocation model, small code model).

## Kernel service imports (stable names, `src/kernel/ksym.rs`)

| Import | Signature (extern "C") | Notes |
|---|---|---|
| `kprintf` | `fn(*const str) ` | serial print (Rust `&str` ABI) |
| `serial_write` | `fn(u8)` | serial putchar |
| `log_str` | `fn(*const u8, usize)` | ABI v2 serial sink |
| `pmm_alloc_frame` / `pmm_free_frame` | `fn() -> u64` / `fn(u64)` | single frame |
| `vmm_map_page` | `fn(u64, u64, u64)` | page map |
| `task_create` / `task_yield` | spawn / yield | |
| `pit_get_ticks` | `fn() -> u64` | |
| `pci_enable_bus_mastering` | `fn(u8, u8, u8)` | bus/slot/func |
| `pci_find_bar0` | `fn(u16, u16, *mut u32) -> u64` | ABI v2; loc = bus<<16\|slot<<8\|func, 0 = not found |
| `mmio_map_range` | `fn(u64, u64) -> u64` | ABI v2; identity map, 0 = failure |
| `dma_alloc_coherent` | `fn(u64, *mut u64) -> *mut u8` | ABI v2; null = failure, phys via out-param |
| `dma_free_coherent` | `fn(*mut u8, u64)` | ABI v2 |
| `aegisfs_sync` | storage sync | |
| `memcpy` / `memset` / `memmove` | standard | compiler-rt surface |
| `port_read_u8/u16/u32`, `port_write_u8/u16/u32` | `fn(u16) -> u{8,16,32}` / `fn(u16, u{8,16,32})` | ABI v2 PIO (RTL8139 module) |
| `pci_read_config` / `pci_write_config` | `fn(u32, u32) -> u32` / `fn(u32, u32, u32)` | ABI v3; loc = bus<<16\|slot<<8\|func, dword-aligned offset (`CAP_PCI`) |
| `dev_get_loc` | `fn(u32) -> u32` | ABI v3; device handle → packed PCI location (`CAP_PCI`) |
| `dev_get_id` | `fn(u32, *mut u32) -> i32` | ABI v3; writes `[vendor\|device<<16, class<<16\|subclass<<8\|prog_if, irq, bus]` (`CAP_PCI`) |
| `dev_get_bar` | `fn(u32, u32, *mut u64) -> i32` | ABI v3; 0 = MMIO BAR, 1 = I/O BAR, negative = error (`CAP_PCI`) |
| `irq_alloc_msi` / `irq_alloc_msix` | `fn(u32, u32, *mut u16) -> i32` | ABI v3; device handle + vector count (1 supported) → vector 0x60..0x7F (`CAP_IRQ`) |
| `irq_register` | `fn(u32, Option<extern "C" fn(*mut c_void)>, *mut c_void) -> i32` | ABI v3; attach a handler to an allocated vector (`CAP_IRQ`) |
| `irq_unregister` / `irq_ack` | `fn(u32) -> i32` | ABI v3; detach / ack (EOI is issued by interrupt exit) (`CAP_IRQ`) |
| `dma_map` / `dma_unmap` | `fn(u64, u64, u32) -> u64` / `fn(u64, u64, u32) -> i32` | ABI v3; identity map without an IOMMU, range-validated (`CAP_DMA_MAP`) |
| `blk_register` / `blk_unregister` | `fn(*const BlockOpsV1, *mut c_void, *mut u32) -> i32` / `fn(u32) -> i32` | ABI v3; module block ops table → kernel block registry slot (`CAP_BLOCK`) |
| `request_firmware` / `release_firmware` | `fn(*const u8, usize, *mut *const u8, *mut usize) -> i32` / `fn(*const u8, usize)` | ABI v3; verifies `/System/Firmware/<name>` (payload + 512-hex Creator RSA signature) before returning a heap copy (`CAP_FIRMWARE`) |

The table holds 24 driver slots (including the above); this list is
the contract for APDRV modules — anything not named here does not
exist for modules. (The same ksym table also carries a separate
service pool — `svc_*` / `vg_*` symbols for `.apsvc` Voidgate
services, ~21 further populated slots. The APDRV loader rejects
service-pool imports outright, and the service loader must not be
used to satisfy APDRV imports either; the pools are distinct trust
surfaces despite sharing the table.)

Capability enforcement (K-04 hardening): declared `abi_caps` are now
enforced in-kernel at import resolution for ABI major >= 1 —
`dma_*` requires `CAP_DMA_COHERENT`, `pci_*` and `port_*` require
`CAP_PCI`, `mmio_*` requires `CAP_MMIO` — and ABI v2 `net_*` exports
are honored only under `CAP_NET_EXPORTS`. Major-0 legacy fixtures
(predate negotiation, caps field unused) remain exempt; retiring
them is tracked residual work. Declared major/caps are retained on
the loaded-module record. `insmod`/`unload_module` additionally
require a non-user (serial) or SYS_ADMIN caller, and `lsmod` masks
module base addresses for user callers.

Modules must not embed pointers to unstable kernel structures; the
import signatures above are the contract. Adding a service requires
a new ksym entry (kernel change); removing/renaming is an ABI break.

## Entry points and exports

Header entries (text offsets): `entry_init() -> i32` (0 = ok),
`entry_fini() -> i32`, `entry_probe(...) -> i32`, `entry_ioctl(cmd: u32,
buf: *mut u8) -> i32`. `entry_probe` is `fn(vendor: u32, device: u32)
-> i32` for ABI < 3 (0 = bind) and `fn(handle: u32) -> i32` for ABI v3
(0 = bind, 1 = not mine, 2 = takeover request).

ABI v3 lifecycle exports (text-relative export offsets, also written
into the metadata descriptor): `apdrv_remove(handle) -> i32`,
`apdrv_suspend(handle, state) -> i32`, `apdrv_resume(handle) -> i32`,
`apdrv_shutdown(handle) -> i32`, `apdrv_handoff(handle) -> i32`. The
kernel keeps them on the module record for the device model; unload
is still refused while devices are bound.

ABI v2 exports (export table, addresses are text-relative offsets):
`net_send(*const u8, usize) -> i32`, `net_recv(*mut u8, usize) -> i32`
(byte count, 0 = none), `net_mac(*mut u8) -> i32` (writes 6 bytes),
`net_ready() -> i32`. When a Running, bound module exports all four,
the kernel network stack (`src/net/mod.rs`, Purple raw-net ABI) uses
it preferentially (`apdrv::net_ops()`); otherwise it falls back to
compiled-in drivers (currently RTL8139).

## APDRVB category bundles

Drivers are staged on AegisFS as signed **category bundles**
(`/System/Drivers/<Category>.apdrvb`, format in
`docs/APDRVB_FORMAT_SPECIFICATION.md`, categories in
`docs/DRIVER_CATEGORIES.md` — 1,113 registered IDs, generated from
`scripts/apdrvb_registry.py`). One bundle per category that has
drivers (Network, GPU, CPU, RAM, Storage, Input, Audio, USB,
Filesystems, ME-empty today); each contains complete `.apdrv`
members with their own signatures. Trust is dual-layer: the bundle
signature (RSA-2048 over the container) is verified first via
`verify_bundle_signature`; a bundle-signature failure rejects the
whole bundle, while a member-signature failure rejects only that
member (partial acceptance, other members continue). CRC is
corruption detection only.

Boot discovery is data-driven: the loader lists `/System/Drivers/`
and loads every `*.apdrvb` (and legacy standalone `*.apdrv`) in name
order through the verified pipeline, then specificity-probes PCI
devices across all members. The former `APDRV_BUNDLE` table and the
GPU `APDRVGPU` concatenation format are retired (GPU members are
ordinary bundle members now; the old magic is rejected diagnostically).
Limits: bundle ≤ 4 MiB, manifest ≤ 256 KiB, members ≤ 256, member
≤ 1 MiB, standalone `.apdrv` ≤ 1 MiB. Unknown category IDs warn and
load on member metadata — recognizing a new category never needs a
kernel rebuild; adding a driver never needs one either (restage the
bundle only).

## Migrated drivers

| Driver | Status |
|---|---|
| **Intel 8254x e1000** (`drivers-modules/e1000/`) | **Binding fix implemented 2026-12-14, signed end-to-end proof pending**: full register/DMA implementation as an independent APDRV. Root causes found: (1) `probe_pci_device` was first-match-wins and the `network.apdrv` fixture (also targeting 8086:100E) bound the NIC first; (2) `build_apdrv.py` generated a *stub fixture* as `e1000.apdrv`, shadowing the genuine crate build (`build_driver_apdrv.py` was wired into no script). Fixes: loader probes in specificity order (exact > wildcard); network fixture retargeted to RTL8139 (0x10EC:0x8139) so it declines Intel; `build_apdrv.py` now builds the genuine crate module via `build_driver_apdrv.py` (vendor exact, device wildcard — crate probe filters 82540EM/82545EM/82574L). Kernel `cargo check` (both feature sets) passes; genuine unsigned packaging verified locally. **Still pending:** Creator-signed rebuild + QEMU boot proving e1000 binds (`bound_devices > 0`, stage logs, MAC/TX/RX). Until then, do not claim module-provided RX/TX. |
| **Realtek RTL8139** (`drivers-modules/rtl8139/`) | **Genuine module built; signed QEMU proof pending** (same status as e1000): polling PIO driver extracted from `src/drivers/rtl8139.rs` (logic preserved verbatim), packaged by `build_apdrv.py` via `build_driver_apdrv.py` (vendor 0x10EC/device 0x8139), boot bundle entry `r8139.apdrv` added. Requires Driver ABI v2 port-I/O exports (`port_read/write_u8/16/32`, added to ksym). Compiled-in `rtl8139.rs` retained as fallback; net stack already prefers bound module `net_*` exports. Unsigned local packaging verified; Creator-signed rebuild + QEMU MAC/TX/RX proof still required before claiming module-provided service. |
| cpu/ram/filesystems/storage/input/gpu/network/audio/usb fixtures | Still fixture modules generated by `scripts/build_apdrv.py` (synthetic entry stubs for loader/registration testing). The real implementations remain compiled into the kernel. Their load success must not be read as hardware functionality. The `network` fixture now targets RTL8139 only (0x10EC:0x8139) so it declines Intel devices owned by e1000. |

Kernel-resident by necessity: serial console (boot log + loader
diagnostics before modules load), PCI enumeration/BAR assignment,
PMM/VMM, scheduler/syscall engine, AegisFS + VFS, network stack
above the NIC, compositor/framebuffer, PS/2 keyboard queue (shell
input before/without modules), and the APDRV loader/AegisDetect
trust path itself.

## Build & deploy a driver module

```bash
# 1. Build + package + sign (passphrase via env, never committed):
AEGIS_CREATOR_KEY_PASSPHRASE=… python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/e1000 --name e1000 \
  --desc "Intel 8254x Gigabit Ethernet (module)" \
  --vendor 0x8086 --device 0xFFFF \
  --out build/drivers_apdrv/e1000.apdrv \
  --signing-key keys/creator_private_key.pem

# 2. Restage the system disk (no kernel rebuild):
python3 build/mkaegisfs_disk target/system.img --format v4 \
  --signing-key keys/creator_private_key.pem \
  --applications-dir build/applications \
  --kernel target/x86_64-unknown-none/debug/aegis64 \
  --kernel-signature target/kernel.sig
python3 scripts/build_uefi_disk.py --development \
  --loader target/Aegisx64.efi --system-disk target/system.img \
  target/purpleos-uefi.img target/purpleos-esp.img
```

`build_apdrv.py` packs category bundles next to the members
(`scripts/apdrvb.py pack/verify/inspect`); `mkaegisfs_disk` stages
`build/drivers_apdrv/*.apdrvb` to `/System/Drivers/` when bundles
exist (legacy `.apdrv` staging only as fallback). Replacing a
driver = rebuild its `.apdrv`, repack its category bundle, restage;
unsigned/corrupt/wrong-ABI bundles or members are rejected at boot
with a specific reason and boot continues on compiled-in fallbacks
(see boot log categories: loaded / skipped (no hardware, missing
file, or empty bundle) / failed with reason).

## Security & lifecycle notes

- AegisDetect is the sole trust authority: RSA-2048 signature over
  the payload is verified for every module (`verify_driver`); CRC is
  corruption detection only. Never bypass verification for modules
  not produced by the sandboxed test workflow (and never commit
  sandbox artifacts).
- Modules execute in Ring 0 in the kernel address space with W^X
  sections. A malicious/buggy signed module can crash the kernel —
  treat signing-key custody as kernel-code custody. **Signed Ring-0
  drivers are trusted kernel code, not sandboxed processes**: there
  is no fault isolation, memory protection, or syscall mediation
  between a driver and the kernel (or user tasks). Capability/import
  gating limits *accidental* surface; it is not a sandbox and must
  never be represented as one.
- No safe runtime unload yet: `unload_module` runs fini and frees
  pages, but outstanding interrupts/DMA/callbacks are not quiesced.
  Boot-time load is the supported lifecycle.
- Audio is not yet an APDRV export class: native audio drivers are compiled-in
  backends behind the single facade in `src/drivers/audio.rs` (see
  `docs/AUDIO_DRIVERS.md`). Shipping audio drivers as signed modules requires an
  audio operation table in this ABI, since only network and block exports exist
  today.
- Missing/corrupt/unsigned/incompatible modules fail closed at load
  (logged, counted) and never partially register.

## Known issues (updated 2026-12-16)

1. **Probe binding precedence — FIXED 2026-12-14:** originally
   `probe_pci_device` returned on the first module whose probe
   returned 0, in registry order, so the `network.apdrv` fixture
   (probe-return 0 for its wildcard) claimed 8086:100E before the
   genuine e1000 module was tried. Diagnosis used temporary DBG
   prints (removed after). Fix: specificity-ordered probing (exact >
   partial > wildcard, fall-through on failure), network fixture
   retargeted to RTL8139 (0x10EC:0x8139), and `build_apdrv.py` now
   packages the genuine e1000 crate module. Boot discovery is now
   data-driven (name-ordered `/System/Drivers` listing) — probing
   order is by specificity, not load order, so this stays fixed.
2. **Genuine NIC modules not yet end-to-end verified:** the binding
   fix is in source (kernel checks pass, genuine modules package
   unsigned locally), but a Creator-signed rebuild + QEMU boot is
   still required to prove binding (`bound_devices > 0`, `net_ops()`
   reachable) and capture MAC/TX/RX stage logs (`e1000 probe: …`,
   `e1000 module: MAC …`) for e1000 and RTL8139. Do not claim
   module-provided RX/TX until then.
3. **Runtime unload restricted:** `unload_module` now refuses modules
   with `bound_devices > 0` (cached `NetOps` copies could otherwise
   call into freed pages), and a nonzero `fini()` leaves the slot in
   `Error` instead of freeing. For unbound modules it still frees
   pages after `fini()` without kernel-side quiescing of interrupts/
   DMA (current genuine modules are polling drivers that quiesce in
   `fini` by clearing ready state), so treat unload as boot-time
   loading only in practice (see lifecycle section).
4. **Sandbox artifacts:** `target/sandbox-*.img` from the
   missing-driver simulation are local test images, not to commit.
5. Fixture modules remain the boot drivers for cpu/ram/filesystems/
   storage/input/gpu/network/audio/usb categories (synthetic
   entry stubs from `build_apdrv.py`); real hardware work for those
   classes is still done by compiled-in drivers in `src/drivers/`.
6. **ABI v3 verified subset (2026-12-16):** the SDK
   (`drivers-modules/sdk`), metadata/match-table packaging, device
   handles, MSI/MSI-X allocation, module block devices and signed
   firmware loading are implemented, and `virtio-blk` /
   `virtio-net` (`drivers-modules/`) pass a QEMU runtime test
   (`scripts/test_qemu_virtio_drivers.py`): both modules load and bind
   by handle, `vblk0` registers with the backing image's capacity and
   a verified sector-0 read, and virtio-net reads its MAC and takes an
   MSI-X vector. Not yet verified: virtio-net RX/TX, virtio-blk writes,
  boot-core handoff, IOMMU-backed DMA, hotplug, and SOF/power
  lifecycle; the boot core is still compiled in. Full plan coverage
  (Waves 2–8) remains open in `DRIVER_EXPANSION_PLAN.md`.

7. **Wireless LAN & USB Bluetooth (2026-12-25):** ABI v3 now enables
   `CAP_WIRELESS = 1 << 14` (`0x4000`) with `WlanOpsV1`,
   `WlanScanEntryV1`, and `wlan_register`/`wlan_unregister`
   (`ksym` slots `63`/`64`). `WiFi.apdrvb` (`NETWORK_WIFI`) packs 90
   unsigned driver skeletons (39 Intel + 17 Killer in
   `drivers-modules/iwlwifi/`, 34 Realtek in `drivers-modules/rtlwifi/`)
   verified through `aegis_detect::verify_wifi_module` and gated on TX
   by VoidGate `POSTROUTE@wlan::tx_frame_checked`. USB Bluetooth
   skeletons (19 Intel `0x8087` in `drivers-modules/btintel/`, 13
   Realtek `0x0BDA` in `drivers-modules/btrtl/`) route through
   `aegis_detect::verify_bt_module` and `src/drivers/bluetooth.rs`
   (`Bluetooth.apdrvb` / `NETWORK_BLUETOOTH` wired in
   `scripts/build_apdrv.py`).
