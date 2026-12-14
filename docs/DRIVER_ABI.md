# APDRV Driver ABI — dynamically loadable hardware drivers

Status: implemented 2026-12-15. Kernel contains the loader, device
discovery, and trust enforcement; hardware-specific implementations
are independent APDRV modules staged on PurpleFS and loaded at boot.
No kernel rebuild is required to add, update, or remove a driver
module (kernel rebuilds are only for kernel/ABI/framework changes).

## Module lifecycle

1. Boot: `apdrv::init()` → `load_matching_drivers()` walks
   `APDRV_BUNDLE` (name, filename, condition, description).
2. Condition gate: `Core` always attempts load; `Category(c)` only if
   PurpleDetect found that hardware category; `PciDevice(v,d)` only
   if that exact device is present.
3. `load()` reads `/System/Drivers/<filename>` from the system volume
   (size-capped: 8 KiB, GPU bundle 256 KiB) and calls `load_image()`.
4. `load_binary()` validates and loads (below); on success the module
   is registered `Running` and its `entry_init` has run (init failure
   unregisters and frees the module).
5. After all bundles, `probe_pci_device()` runs for every discovered
   PCI device: matching modules' `entry_probe(vendor, device)` is
   called; returning 0 binds the device (`bound_devices += 1`).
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
| 0 | Legacy fixture ABI: init/probe/ioctl + ksym imports only. Accepted for the fixture modules in `build/drivers_apdrv/`. |
| 2 | Current: capabilities + named exports (below). Unknown majors are rejected: `"Incompatible driver ABI version"`. |

Capability bits (module-declared requirements): `1`=DMA_COHERENT,
`2`=PCI, `4`=MMIO, `8`=NET_EXPORTS. Kernel rejects unknown bits:
`"Unsupported driver capabilities"`.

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
| `purplefs_sync` | storage sync | |
| `memcpy` / `memset` / `memmove` | standard | compiler-rt surface |

Modules must not embed pointers to unstable kernel structures; the
import signatures above are the contract. Adding a service requires
a new ksym entry (kernel change); removing/renaming is an ABI break.

## Entry points and exports

Header entries (text offsets): `entry_init() -> i32` (0 = ok),
`entry_fini() -> i32`, `entry_probe(vendor: u32, device: u32) -> i32`
(0 = bind), `entry_ioctl(cmd: u32, buf: *mut u8) -> i32`.

ABI v2 exports (export table, addresses are text-relative offsets):
`net_send(*const u8, usize) -> i32`, `net_recv(*mut u8, usize) -> i32`
(byte count, 0 = none), `net_mac(*mut u8) -> i32` (writes 6 bytes),
`net_ready() -> i32`. When a Running, bound module exports all four,
the kernel network stack (`src/net/mod.rs`, Purple raw-net ABI) uses
it preferentially (`apdrv::net_ops()`); otherwise it falls back to
compiled-in drivers (currently RTL8139).

## Migrated drivers

| Driver | Status |
|---|---|
| **Intel 8254x e1000** (`drivers-modules/e1000/`) | **Code migrated, binding not yet verified end-to-end**: full register/DMA implementation compiled as an independent APDRV and loaded from `/System/Drivers/e1000.apdrv` at boot (signature + CRC + relocations pass, `entry_init` runs). No e1000 code remains in the kernel image. **Known blocker (2026-12-15):** `probe_pci_device` is first-match-wins in registry order, and the `network.apdrv` fixture's probe returns 0 for the 8086:100E device *before* the e1000 slot is tried — so the fixture binds the NIC and the genuine module's probe never runs for its own device (`bound_devices` stays 0, `net_ops()` is None). Fix direction: prefer exact vendor:device matches over wildcard/category matches in `probe_pci_device`, and/or make fixture probes decline devices they don't implement. Until then, do not claim module-provided RX/TX. |
| cpu/ram/filesystems/storage/input/gpu/network/audio/usb fixtures | Still fixture modules generated by `scripts/build_apdrv.py` (synthetic entry stubs for loader/registration testing). The real implementations remain compiled into the kernel. Their load success must not be read as hardware functionality. |

Kernel-resident by necessity: serial console (boot log + loader
diagnostics before modules load), PCI enumeration/BAR assignment,
PMM/VMM, scheduler/syscall engine, PurpleFS + VFS, network stack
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
python3 build/mkpfs2_disk target/system.img --format v4 \
  --signing-key keys/creator_private_key.pem \
  --applications-dir build/applications \
  --kernel target/x86_64-unknown-none/debug/aegis64 \
  --kernel-signature target/kernel.sig
python3 scripts/build_uefi_disk.py --development \
  --loader target/Aegisx64.efi --system-disk target/system.img \
  target/purpleos-uefi.img target/purpleos-esp.img
```

`mkpfs2_disk` stages `build/drivers_apdrv/*.apdrv` to
`/System/Drivers/` (plus `e1000.apdrv` from `build/` fallback).
Replacing a driver = new `.apdrv` + restage; unsigned/corrupt/
wrong-ABI modules are rejected at boot with a specific reason and
boot continues on compiled-in fallbacks (see boot log categories:
loaded / skipped-no-hardware / failed with reason).

## Security & lifecycle notes

- AegisDetect is the sole trust authority: RSA-2048 signature over
  the payload is verified for every module (`verify_driver`); CRC is
  corruption detection only. Never bypass verification for modules
  not produced by the sandboxed test workflow (and never commit
  sandbox artifacts).
- Modules execute in Ring 0 in the kernel address space with W^X
  sections. A malicious/buggy signed module can crash the kernel —
  treat signing-key custody as kernel-code custody.
- No safe runtime unload yet: `unload_module` runs fini and frees
  pages, but outstanding interrupts/DMA/callbacks are not quiesced.
  Boot-time load is the supported lifecycle.
- Missing/corrupt/unsigned/incompatible modules fail closed at load
  (logged, counted) and never partially register.

## Known issues (2026-12-15)

1. **Probe binding precedence (blocks e1000 verification):**
   `probe_pci_device` returns on the first module whose probe
   returns 0, in registry order. Fixture modules (`network.apdrv`
   etc., generated by `scripts/build_apdrv.py`) probe-return 0 for
   any device matched by their header wildcard, so a fixture can
   claim a device (e.g. the e1000 NIC, 8086:100E) before the genuine
   module is tried. Observed via temporary DBG prints in
   `probe_pci_device` (removed after diagnosis): for dev 0x100E the
   sequence was `network rc=0` (bound, function returned) and the
   e1000 slot was never probed for that device. Fix: score matches
   (exact vendor:device > wildcard > category) and bind the best;
   fixtures should decline devices they don't implement.
2. **e1000 module not yet end-to-end verified:** loads, authenticates
   (real Creator signature), relocates and registers `Running`, but
   `bound_devices == 0` due to issue 1 — its `net_*` exports are not
   yet reachable via `net_ops()`, and no MAC/TX/RX proof has been
   captured. The module's own stage logs (`e1000 probe: …`,
   `e1000 module: MAC …`) exist but have not been observed yet.
3. **Runtime unload unsafe:** `unload_module` runs fini + frees
   pages without quiescing interrupts/DMA/callbacks. Boot-time
   loading only (see lifecycle section).
4. **Sandbox artifacts:** `target/sandbox-*.img` from the
   missing-driver simulation are local test images, not to commit.
5. Fixture modules remain the boot drivers for cpu/ram/filesystems/
   storage/input/gpu/network/audio/usb categories (synthetic
   entry stubs from `build_apdrv.py`); real hardware work for those
   classes is still done by compiled-in drivers in `src/drivers/`.
