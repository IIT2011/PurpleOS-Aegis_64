# Purple OS Driver Expansion Plan

**Status:** Partially implemented 2026-12-16. Phase 0 foundation (ABI v3 metadata/match tables,
device handles, IRQ/MSI-X, DMA map, signed firmware, block ops vtable, driver SDK) and the first
Wave 1 drivers (`virtio-blk`, `virtio-net`) are implemented and pass a QEMU runtime test
(`scripts/test_qemu_virtio_drivers.py`). Everything else in this document (boot-core refactor and
handoff, IOMMU, hotplug/power lifecycle, remaining device classes, real-hardware HIL) is still
planned, not implemented. See the status notes in `docs/DRIVER_ABI.md`.
**Date:** 2026-12-16
**Branch:** `Aegis_Purple`
**Decision record:** Option A is locked — the kernel keeps a minimal **boot core** only; every actual driver ships as a signed APDRV module on the system volume. The expansion goal is **full coverage for all device classes, including real hardware**, with verification status tracked honestly per driver.

Related documents: [DRIVER_ABI](DRIVER_ABI.md), [APDRVB format](APDRVB_FORMAT_SPECIFICATION.md), [Driver support matrix](PURPLE_OS_DRIVER_SUPPORT_MATRIX.md), [Driver categories](DRIVER_CATEGORIES.md), [Security model](SECURITY_MODEL.md), [AegisFS contract](AEGISFS_V3_CONTRACT.md).

---

## 1. Scope and definitions

### 1.1 Residency rule

> **Every driver lives in `/System/Drivers` as a signed module. The kernel contains only the bootstrap paths needed to reach that folder and run the APDRV loader.**

The compiled-in code is not a driver. It is *boot machinery*: enough polled I/O to mount the root volume once, after which the corresponding full module takes over the hardware (handoff) and the boot core becomes inert.

| Term | Meaning |
|---|---|
| **Boot core** | Minimal compiled-in polled mount/console code: ATA PIO, AHCI, NVMe, USB (live profile), linear framebuffer, serial/PS-2 console. Fixed allowlist, size-capped, CI-enforced. |
| **Module** | Signed `.apdrv` member inside a `.apdrvb` category bundle under `/System/Drivers`. Ring-0 trusted code. |
| **Class driver** | Generic driver for a USB/PCI/ACPI device class, driven by descriptors/spec tables (e.g. USB HID, mass storage, CDC-ECM). |
| **Vendor driver** | Device-specific driver for a family of controllers (e.g. e1000e, NVMe, i915 modeset). |
| **Quirk table** | Data-driven overrides (IDs, delays, broken descriptors) kept out of code paths. |
| **HIL** | Hardware-in-the-loop: validation on a real machine with a documented model and result. |
| **Tier** | Verification level of a driver (§5.2). A driver's tier is recorded in its README and the support matrix. |

### 1.2 What "full support for everything" means

Supporting literally every peripheral ever built is unbounded, so the plan defines **full coverage** as five properties, all of which the program must hold:

1. **Every device class has a generic driver** — no class is unhandled because a vendor model is missing (PCI classes, USB classes, ACPI platform devices, storage, audio, display, input, net, wireless, camera, security, sensors).
2. **High-volume real devices have vendor-specific drivers** — the controllers found on common laptops, desktops, servers and USB sticks.
3. **The long tail is handled by data, not code** — quirk tables, class drivers, and firmware so rare devices work without new kernel/driver binaries where the spec allows.
4. **Any device can be added out-of-tree without a kernel rebuild** — the SDK + ABI v3 cover every resource a real driver needs (IRQ, MSI/MSI-X, DMA/IOMMU, firmware, hotplug, power, bus access) and category IDs are open-ended.
5. **Nothing is called "supported" without evidence** — every driver carries a verification tier (§5.2). Unverified code is labeled unverified; compile-only is never presented as runtime verification.

### 1.3 Non-goals for the first pass

- A full 3D GPU userspace driver stack (2D modeset is in scope; command submission stays with existing IGD/AMD/NVIDIA staging work).
- 802.11 is scoped as its own sub-design (MLME/regulatory/crypto) inside Wave 7, not treated as a simple driver.
- ARM64 device-tree driver bring-up is a separate track; this plan is x86-64 first, but the bus/device model is arch-neutral and leaves a clean port point (§10.4).
- Porting GPL vendor code: drivers are implemented from specs/datasheets in Pure Rust. Public documentation references are recorded per driver.

---

## 2. Verified baseline (as of this document)

Facts confirmed in the tree, to keep the plan grounded:

| Area | Current state | Evidence |
|---|---|---|
| Loader | Data-driven discovery of every `*.apdrvb` / standalone `*.apdrv` in `/System/Drivers`, name order; bundle-then-member RSA-2048 verification; W^X mapping; specificity-ordered PCI probing | `src/kernel/apdrv.rs`, `docs/DRIVER_ABI.md`, `docs/APDRVB_FORMAT_SPECIFICATION.md` |
| ABI | ABI major 0 (legacy fixtures; retirement tracked, still accepted), 2 (caps + named exports) and 3 (current: metadata descriptor, match table, device handles, lifecycle) accepted; capability bits are enforced at import/export resolution | `src/kernel/apdrv.rs`, `docs/DRIVER_ABI.md` |
| Kernel service imports | 24-slot ksym driver contract (`ksym.rs`) | `src/kernel/ksym.rs`, `docs/DRIVER_ABI.md` |
| Module workspace | `drivers-modules/e1000`, `drivers-modules/rtl8139`; built by `scripts/build_driver_apdrv.py` | `drivers-modules/`, `scripts/build_driver_apdrv.py` |
| Categories | 1113 registry entries; bundles staged for CPU/RAM/GPU/Storage/Network/Input/Audio/USB/Filesystems/ME | `docs/DRIVER_CATEGORIES.md`, `docs/APDRVB_FORMAT_SPECIFICATION.md` |
| Compiled-in code | Storage (`ata_pio`, `ahci`, `nvme`, `sd`, `usb` stubs), `rtl8139` fallback, HDA audio, PS/2 input, VGA/Bochs fb, Intel/AMD/NVIDIA GPU staging, USB, PCI, IOMMU helper | `src/drivers/` |
| Block devices | `BlockDevice` trait + static registry, 16 slots, canonical paths | `src/drivers/block_dev.rs` |
| Boot channel | Loader verifies kernel; boot info carries a `MultibootInfo` module list that is currently unused | `src/arch/x86_64/boot.rs:76-77`, `boot/uefi/` |
| Real-hardware support | Mostly compiled-in and partial; e1000 is module-only; most category bundles are loader fixtures | `docs/PURPLE_OS_DRIVER_SUPPORT_MATRIX.md` |

Gaps this plan closes: no IRQ/MSI API for modules, no DMA mapping/IOMMU API, no device-handle model, no firmware loader, no hotplug, no power management, no handoff protocol, non-modular boot-critical storage, and no automated multi-device test matrix.

---

## 3. Residency model (Option A)

### 3.1 Boot-core allowlist

Compiled-in, polled, single-device, no IRQ, no hotplug, no recovery beyond timeouts:

| Unit (new files under `src/drivers/storage/` unless noted) | Capability | Profiles |
|---|---|---|
| `bootcore_ata.rs` | Legacy IDE/ATA PIO sector read | installed, live |
| `bootcore_ahci.rs` | One AHCI port, one command slot, polled read | installed, live |
| `bootcore_nvme.rs` | Admin queue + one I/O queue pair, first active namespace, polled 4 KiB reads | installed, live |
| `bootcore_usb.rs` | xHCI first, EHCI second; root hub + one hub level; USB BOT mass storage + SCSI READ(10) | live only |
| `src/drivers/bootcore_fb.rs` | Linear framebuffer init (Bochs/VGA/simpledrm) | installed, live |
| `src/drivers/serial.rs`, `keyboard.rs` (existing) | Early serial + PS/2 console | installed, live |
| Kernel core services (not drivers) | PMM/VMM, GDT/IDT, APIC/IOAPIC/PIT, PCI enumeration, ACPI table scan, AegisFS engine | existing |

Rules:

- Boot core units must fit a published **size budget** (checked by CI; initial ceiling 6,000 lines excluding tests, re-baselined only by a reviewed doc change).
- No IRQ handling, no DMA descriptors, no multi-device enumeration, no hotplug, no error recovery loops without tick deadlines.
- Every boot-core mount path must be exercised by at least one QEMU config (`scripts/test_qemu_*` pattern) in CI.

### 3.2 Compile-time and image profiles

Two signed image profiles share one code base:

| Profile | Boot core units | Intended use |
|---|---|---|
| `installed` | ATA + AHCI + NVMe | Fixed-disk installs (desktop/laptop/server) |
| `live` | ATA + AHCI + NVMe + USB (xHCI/EHCI) | Live/installer media on USB |

The profile is a build-time selection in `Cargo.toml`/`scripts/build_aegis_efi.py` (e.g. Cargo features `bootcore-usb`). The full USB/storage driver modules remain on disk in both profiles.

### 3.3 Boot handoff (core → module)

The current block registry holds `&'static mut dyn BlockDevice` trait objects (`src/drivers/block_dev.rs`), which a module cannot implement across the ABI. Handoff therefore requires a C-compatible ops vtable (part of Phase 0):

1. Registry entries become `{ ops: *const BlockOpsV1, ctx: *mut c_void, owner: OwnerTag, replaceable: bool }` where `BlockOpsV1` is a `#[repr(C)]` table of `extern "C"` function pointers (`read`, `write`, `flush`, `capacity`, `quiesce`, `release`). The boot core implements `BlockOpsV1`; modules export the same table.
2. When a module's `probe` claims the controller already served by a boot-core entry, it returns `APDRV_PROBE_TAKEOVER` (2) instead of `APDRV_PROBE_BOUND` (0).
3. Kernel takeover sequence: stop new I/O to that device → wait in-flight I/O drain (bounded) → call core `quiesce()` → call module `ops_handoff(handle)` → atomically repoint the registry entry's ops/ctx → call core `release()` → mark the boot-core path inert.
4. If any step fails: repoint back to the core ops, log, continue boot. A failed handoff degrades performance at worst; it never destabilizes the mounted root.
5. Only entries flagged `replaceable` (boot-core-created) can be taken over. A module can never replace another module's device through handoff.

### 3.4 Failure policy

- Missing/invalid boot-module signature after mount: module rejected, boot core keeps serving root, system boots degraded and logs a clear diagnostic.
- Missing root controller support or unreadable root volume: halt with an explicit message (unchanged fail-closed behavior).
- Handoff never blocks boot.

### 3.5 Enforcement

- **Residency manifest:** a checked-in list of allowed compiled-in driver-like files and symbols; a CI script (`scripts/check_bootcore.py`, new) fails if anything under `src/drivers/` outside the allowlist gains a driver entry point or grows unreviewed.
- **Boot log tags:** every compiled-in boot path prints `CORE:<name>` and every loaded module prints `MODULE:<name> (<path>)`.
- **Migration rule:** a compiled-in driver is deleted only after its module replacement passes the matrix (§8) and handoff tests.

---

## 4. Phase 0 — enabling architecture (do first)

Everything in Waves 1–8 depends on these. Phase 0 is a single coordinated ABI/kernel change window.

### 4.1 Driver ABI v3

The 240-byte APDRV header has no spare fields (`reserved` carries ABI major + 16-bit caps). ABI v3 therefore keeps the container and header unchanged and defines a **mandatory descriptor at `.rodata` offset 0** for modules with `abi_major = 3`:

```
ApdrvMetaV3 (64 bytes, native-endian, no relocations/pointers):
  magic       u32   "APM3"
  version     u16   3
  size        u16   64
  caps_hi     u32   extended capability bits (when the 16-bit mask is exhausted)
  match_off   u32   offset into .rodata of match table
  match_count u32   number of match entries
  ops_remove  u32   text offset or u32::MAX
  ops_suspend u32
  ops_resume  u32
  ops_shutdown u32
  ops_handoff u32
  flags       u32   bit0 hotplug-capable, bit1 takeover-capable
  reserved    [u32; 6]
```

Loader checks for `abi_major == 3`: rodata exists, `size >= 64`, magic/version match, match table inside rodata, every op offset inside text, `caps_hi` supported. Failure rejects the module.

**Match table entry** (`ApdrvMatchV3`, 24 bytes, `#[repr(C)]`):

```
bus: u32       1=PCI (APDRV_MATCH_BUS_PCI); other bus kinds are design-only
flags: u32     bit0 any, bit1 vendor, bit2 device, bit3 class, bit4 subclass,
               bit5 prog_if, bit6 acpi-hid
vendor: u16
device: u16
class: u8
subclass: u8
prog_if: u8
pad: u8
acpi_hid: u32  4 chars packed
reserved: u32
```

The field order, types and 24-byte size match `src/kernel/apdrv.rs`
(`ApdrvMatchV3`) and `drivers-modules/sdk/src/lib.rs`.

**Device handles:** the kernel's bus model (§4.3) exposes an opaque `u32` handle. New accessor imports (`dev_get_bar`, `dev_get_irq`, `dev_get_id`, `dev_get_usb_info`) let a module query its device without passing kernel structs across the ABI.

**Lifecycle:**

- `probe(handle) -> i32`: `0` = bound, `2` = takeover request, `1` = not mine, negative = error. (ABI v2 `probe(vendor, device)` retained for old modules.)
- `remove(handle)`, `suspend(handle, state)`, `resume(handle)`, `shutdown(handle)` from metadata ops.
- `handoff(handle)` for boot-core takeover (§3.3).
- **Unload contract:** kernel refuses unload while a module owns IRQs, DMA mappings, or bound devices; it calls `remove` per device and requires successful quiesce before `fini` and page release.

**Compatibility policy:** ABI v2 stays accepted through Wave 2; ABI major 0 (legacy fixtures) is still accepted by the loader today, and its retirement remains tracked residual work (see `docs/DRIVER_ABI.md`).

### 4.2 Capability matrix and import gating

Extend the 16-bit capability mask (existing bits 0–3 kept; all new bits proposed):

| Bit | Capability | Required for imports / actions |
|---:|---|---|
| 0 | `DMA_COHERENT` | `dma_alloc_coherent`, `dma_free_coherent` (existing) |
| 1 | `PCI` | `pci_*`, `port_*` (existing) |
| 2 | `MMIO` | `mmio_map_range` (existing) |
| 3 | `NET_EXPORTS` | `net_*` exports (existing) |
| 4 | `IRQ` | `irq_alloc_msi`, `irq_alloc_msix`, `irq_register`, `irq_unregister`, `irq_ack` |
| 5 | `DMA_MAP` | `dma_map`, `dma_unmap`, `iommu_domain_*` |
| 6 | `FIRMWARE` | `request_firmware`, `release_firmware` |
| 7 | `BLOCK` | `blk_register`, `blk_unregister` |
| 8 | `FS` | `fs_register`, `fs_unregister` |
| 9 | `INPUT` | `input_register`, `input_unregister` |
| 10 | `AUDIO` | `audio_pcm_register`, `audio_ctl_register` |
| 11 | `DISPLAY` | `display_register`, `display_set_mode`, `display_page_flip` |
| 12 | `USB` | `usb_*` class/device APIs |
| 13 | `POWER` | `acpi_*`, `power_register`, `thermal_*` |
| 14 | `WIRELESS` | `wlan_register`, `bt_register` |
| 15 | `ACCEL` | `accel_register`, `crypto_register` |

Rules:

- Every declared capability must be reachable from at least one import the module actually uses; a cap with no corresponding import is rejected at load (keeps declarations meaningful).
- No module may import symbols outside its declared caps, even if the symbol exists in ksym.
- Existing ABI v2 modules keep their current enforcement.
- `caps_hi` in the descriptor is the overflow path if more capabilities are needed later; do not widen the header ad hoc.

### 4.3 Bus and device model (new `src/kernel/driver_model.rs`)

- **Device objects:** `BusKind` + stable ID (PCI `segment:bus:dev:func`; USB bus + port path; ACPI HID + UID; I2C bus + address; virtio-mmio base).
- **Bus enumeration:** PCI (existing scan generalized), USB (after xHCI/EHCI core loads), ACPI namespace, I2C/SMBus (after controller drivers).
- **Binding:** one driver per device. Matching precedence: exact ID > class/prog-if > wildcard; order deterministic (registry order within a tier). Boot-core-claimed devices are visible as `replaceable`.
- **Driver state machine:** `Loaded → Bound → Suspended → Removing → Removed`, invariant-checked.
- **Introspection:** a `devices` command (registered in `cmd.dtbase` via `scripts/generate_cmd_dtbase.py`, never hardcoded per `AGENTS.md`) lists the device tree with bound driver, bus, caps, and boot-core/module tag.
- **Hotplug:** bus drivers raise add/remove events; kernel serializes probe/remove against module unload.

### 4.4 Driver SDK (`drivers-modules/sdk/`, new)

A dependency-free `#![no_std]` workspace member consumed by every driver crate:

| Module | Provides |
|---|---|
| `header` | `apdrv_module!` macro emitting the v3 metadata descriptor, match table, and exported symbol names |
| `pci` / `usb` / `acpi` | Match-table builders and typed device-handle accessors |
| `mmio` | Bounds-checked volatile register wrapper, bitfield macros |
| `dma` | RAII coherent/mapped buffer types over `dma_*` imports |
| `irq` | Handler registration macro with a typed context pointer |
| `log` | `log!`/`warn!` routed to `log_str` |
| `err` | Shared negative error codes and probe result constants |
| `test` | Host-side test helpers for descriptor/table parsers (pure Rust, no kernel) |

Build integration: `scripts/build_driver_apdrv.py` learns the SDK target and validates the emitted metadata; all driver crates build for `x86_64-unknown-none` with the existing no-GOT/small-code-model contract.

### 4.5 Firmware loader

- Signed blobs in `/System/Firmware/<vendor>/<name>.fw` with a small signed manifest; same RSA-2048 Creator chain, domain-separated from APDRV signatures.
- New imports `request_firmware(name, *mut ptr, *mut len)`, `release_firmware(ptr)`, gated by `CAP_FIRMWARE`.
- Kernel verifies the manifest and blob signature before returning a copy; modules never parse signature trailers.
- Fail-closed: missing/invalid firmware fails the probe; no unsigned blob ever loads.

### 4.6 DMA and IOMMU

- Existing `dma_alloc_coherent` retained; add `dma_map(phys, len, dir) -> dma_addr`, `dma_unmap(dma_addr, len, dir)`, and per-device IOMMU domains.
- With an IOMMU (Intel VT-d / AMD-Vi — new drivers in Wave 6 or earlier if available), every module DMA mapping is scoped to its device domain; without one, DMA is identity-mapped and the module remains fully trusted (documented trust boundary).
- IOMMU faults are reported per device and do not panic the kernel.
- Kernel verifies buffer ownership: a module cannot map physical memory it did not allocate.

### 4.7 Power management and hotplug

- Generic `suspend`/`resume`/`shutdown` lifecycle ops in ABI v3.
- Kernel power coordinator: quiesce drivers in reverse probe order, call power ops with deadlines, resume in order.
- Bus-level hotplug events (PCIe, USB) call `probe`/`remove`.
- Runtime PM (autosuspend) deferred to Wave 6; the ABI carries the hooks from day one.

### 4.8 Test harness and CI gates

- **QEMU matrix** (`scripts/test_qemu_driver_matrix.py`, new; modeled on existing `scripts/test_qemu_*.py`): boots a set of QEMU configurations, loads Creator/dev-key-signed modules, asserts probe log lines and one functional smoke test per driver (I/O round trip, packet TX/RX, key event, tone buffer, mode set), all with the ephemeral signing key. Reports runtime evidence only — compile-only is labeled compile-only.
- **Negative tests:** unsigned module, bad member signature, wrong ABI major, unsupported cap bit, unauthorized import, oversized/corrupt bundle, unload-while-bound — each must be rejected with a distinct reason.
- **Handoff tests:** boot core serves root → module takes over → I/O continues; injected module failure leaves the core serving.
- **Fuzzing:** host-side harness built on the SDK test helpers for USB descriptors, HID report descriptors, EDID, APM metadata, APDRV headers, and ACPI tables.
- **Boot-core checks:** allowlist + size budget (§3.5).

### 4.9 Packaging, categories, and metadata

- New category IDs are added to `scripts/apdrvb_registry.py` / `docs/DRIVER_CATEGORIES.md` as needed; the loader already accepts unknown IDs with a warning, so no kernel rebuild is required for new categories.
- Every driver module ships a `README.md` with: hardware IDs, category, declared caps, verification tier, last verified configuration (QEMU command or HIL machine), known quirks.
- A generated coverage table (`scripts/gen_driver_coverage.py`, new) renders those READMEs into `docs/DRIVER_COVERAGE.md`; the support matrix links to it.

---

## 5. Coverage strategy for "everything"

### 5.1 Four mechanisms, in order of preference

1. **Class drivers** — handle an entire USB/PCI/ACPI class from descriptors/tables. Most long-tail devices need only this.
2. **Vendor driver families** — one module per controller family (e.g. `e1000e` covers I219/I217/82574 etc. via ID table), not per product.
3. **Data over code** — quirk tables, firmware, match IDs. Adding a device to an existing family is a data change, not new logic.
4. **SDK + ABI** — for genuinely new hardware, a new signed module built out-of-tree with no kernel change.

### 5.2 Verification tiers (evidence rule)

| Tier | Meaning |
|---|---|
| **T0 — Unverified** | Code exists, never executed on hardware or emulator. Must be labeled unverified in every doc. |
| **T1 — QEMU** | Automated QEMU functional test passes in CI. |
| **T2 — HIL smoke** | Boot + probe + one functional test on a named real machine. |
| **T3 — HIL sustained** | T2 plus repeated runs, error paths, suspend/resume, hotplug where applicable. |

A driver is only listed as "supported" in the matrix at T2 or above; T1 is "QEMU-verified only"; T0 is "experimental/unverified". No inflating tiers.

### 5.3 Priority

Order by (real-hardware reach × QEMU verifiability) ÷ effort: enablers → virtio (reference SDK drivers) → storage/USB/input (bootable real laptops) → network/audio → graphics 2D → platform/power → wireless/camera/accelerators → long tail.

---

## 6. Expansion waves

Effort keys: **S** < 1 week, **M** 1–2 weeks, **L** 3–5 weeks, **XL** 6+ weeks (one engineer, including tests).

### Wave 1 — virtio family (SDK reference drivers)

**Goal:** prove ABI v3/SDK/handoff end-to-end on QEMU-verifiable devices.

| Driver | Category | Notes | Effort |
|---|---|---|---|
| `virtio-core` | core lib | PCI transport (modern + legacy), virtqueue ring management, feature negotiation | M |
| `virtio-blk` | Storage | Block device + handoff for root | M |
| `virtio-net` | Network | Netdev registration, multi-queue | M |
| `virtio-gpu` | GPU | 2D resource + framebuffer | M |
| `virtio-input` | Input | Keyboard/pointer/tablet events | S |
| `virtio-snd` | Audio | PCM playback/capture | S |
| `virtio-console` | Console | Port multiplexing | S |
| `virtio-rng` | Security | Entropy source into kernel pool | S |
| `virtio-balloon` | RAM | Memory reclaim cooperation | S |
| `virtio-scsi` | Storage | SCSI over virtio | M |

**Exit:** all pass QEMU smoke tests; booting with root mounted by boot core and taken over by `virtio-blk`; virtio-core becomes the SDK example.

### Wave 2 — storage and filesystems

| Driver | Notes | Verification | Effort |
|---|---|---|---|
| AHCI full | Multi-port, NCQ, hotplug, port multiplier, handoff | QEMU q35 | L |
| NVMe full | Multi-queue, namespaces, admin passthrough, TRIM/flush, handoff | QEMU nvme + HIL | L |
| USB mass storage | BOT + UAS, multi-LUN, error recovery | QEMU xHCI | L |
| SDHCI | SD/eMMC/SDIO, card detect | HIL only | L |
| Optical/ATAPI | CD/DVD read, tray events | QEMU | M |
| Floppy | Legacy fallback, best-effort | QEMU | S |
| ISO9660 / UDF | Read-only optical + live media | QEMU | M |
| FAT32 / exFAT | Read/write, fsck-lite | QEMU + HIL | L |
| NTFS | Read first, write later, documented boundary | HIL | L |
| ext4 | Read-only first, journaling replay boundary documented | HIL | XL |
| HFS+ / APFS | Read-only, best-effort | HIL | M |
| squashfs / tarfs | Read-only images | QEMU | S |

Filesystem modules register via the new `fs_register` interface (`CAP_FS`) and are tested against images with known hashes.

**Exit:** live USB image boots from USB mass storage (boot core) and hands off to the full module; data disks of FAT/exFAT/NTFS/ext4 read/write verified per tier.

### Wave 3 — USB stack breadth

| Component | Notes | Verification | Effort |
|---|---|---|---|
| xHCI host | Ports, hubs, bandwidth, hotplug, suspend/resume | QEMU q35 + HIL | XL |
| EHCI host | USB 2.0, periodic schedules | QEMU + HIL | L |
| UHCI / OHCI | Legacy hosts (see §13 decision) | QEMU + HIL | L together |
| Hub driver | Multi-level, power switching | QEMU | M |
| USB HID core | Report-descriptor parser (fuzzed), keyboard/mouse/gamepad/sensors | QEMU + HIL | L |
| CDC-ACM | Serial class | QEMU + HIL | M |
| CDC-ECM / NCM | Ethernet class, RNDIS for phones where feasible | QEMU + HIL | M |
| USB audio | UAC1/UAC2 playback/capture | QEMU + HIL | L |
| USB video (UVC) | Camera frames into camera API | HIL | L |
| USB printer | Class 7 passthrough to print service | HIL | M |
| USB smartcard | CCID | HIL | M |
| USB Bluetooth HCI | Transport for Wave 7 stack | HIL | M |

**Exit:** xHCI + HID + mass storage verified on QEMU and one real laptop; hotplug add/remove correct under repeated plug cycles.

### Wave 4 — input, audio, console, network

| Area | Drivers | Verification | Effort |
|---|---|---|---|
| Input | HID core (above), PS/2 keyboard/mouse/touchpad, I2C-HID touchpads/touchscreens, serial tablets | QEMU + HIL | L |
| Audio | HDA (codec graph, playback/capture, jack detect, HDMI audio), USB audio (above), AC'97, virtio-snd | QEMU + HIL | L |
| Console | 16550/16550A UART, USB serial, virtio-console, SPI/UART variants | QEMU + HIL | M |
| Network | e1000e family (I219/I217/82574), igb, igc, r8169 family, r8152 USB, ax88179 USB, e1000, rtl8139 | QEMU + HIL | XL |
| Network virtual | Hyper-V netvsc, Xen netback, virtio-net (Wave 1) | QEMU/HIL | M |
| Netdev model | Registration, queues, offloads, link state, MAC/MTU, stats | core | M |

**Exit:** a real laptop has working keyboard, touchpad, audio, and wired Ethernet via modules; the support matrix lists each with tier.

### Wave 5 — display (2D modesetting)

Prerequisite kernel work: **KMS-style display model** — connector/encoder/crtc objects, EDID parsing, mode setting, dumb buffers, page flip, cursor plane, damage/flip events to the compositor. `bootcore_fb` remains the firmware/simpledrm fallback.

| Driver | Notes | Verification | Effort |
|---|---|---|---|
| virtio-gpu 2D | Reference driver | QEMU | M |
| bochs / QXL | QEMU default display; QXL later | QEMU | M |
| simpledrm/fbdev | Linear framebuffer only | QEMU + HIL | S |
| Intel i915 2D | All gens via GMBUS/DDI/DP/HDMI; schedule/LUT setup only, no command submission | HIL | XL |
| AMD amdgpu 2D | DCE/DC display block | HIL | XL |
| NVIDIA 2D | Modeset only, where documented | HIL | XL |
| Panel/backlight | DPMS, brightness, lid | HIL | M |

**Exit:** compositor runs at native modes on QEMU and at least one Intel + one AMD real machine with 2D acceleration off; boot core fb used only until the module takes over.

### Wave 6 — platform, power, sensors, virtualization

| Component | Notes | Verification | Effort |
|---|---|---|---|
| ACPI core + AML interpreter | Table parse, namespace, EC, methods; likely a kernel service, driven by `acpi_*` imports | QEMU + HIL | XL |
| IOAPIC routing / MSI | Kernel service needed by IRQ ABI | QEMU | L |
| HPET | High-res timer | QEMU + HIL | M |
| RTC variants | CMOS, ACPI RTC, Wake | QEMU + HIL | S |
| Watchdog | iTCO, SP5100, ACPI WDAT | HIL | M |
| Thermal | ACPI thermal zones, RAPL, coretemp | HIL | M |
| Battery / AC / EC | ACPI battery, AC adapter, EC access | HIL | M |
| Fans / hwmon | Super I/O, I2C sensors, PWM | HIL | L |
| I2C / SMBus / SPI / GPIO | Bus controllers (also used by touchpads/sensors) | QEMU + HIL | L |
| PCIe hotplug | Port services, attention button | QEMU | M |
| Thunderbolt / USB4 | Basic tunnel management, PCIe hotplug behind it | HIL | XL |
| TPM 2.0 | CRB/TIS interface, measured boot hook | QEMU swtpm + HIL | L |
| Virtualization guests | Hyper-V, Xen PV, VMware balloon/pvclock | QEMU/HIL | M |

### Wave 7 — wireless, camera, security, accelerators

Requires Wave 0/3/6 (firmware loader, USB, ACPI/PCIe).

| Area | Scope | Verification | Effort |
|---|---|---|---|
| WiFi | 802.11 MAC/MLME design (scan, auth/assoc, WPA2/WPA3 via kernel crypto, regulatory), then drivers: Intel iwlwifi family, MediaTek mt76, Realtek rtw88/89, Atheros ath9k/ath10k/ath11k; firmware via loader | HIL | XL for stack + per family |
| Bluetooth | HCI core, L2CAP, RFCOMM, HIDP, audio profiles; USB/UART transports | HIL | XL |
| Cellular | MBIM/QMI modems, AT command channel, SIM | HIL | L |
| Camera | UVC (Wave 3), MIPI CSI-2 + sensor drivers (IMX/OV families), ISP pipeline minimal | HIL | XL |
| Security | TPM (above), fingerprint sensors (match-on-chip class), smartcard (CCID above) | HIL | L |
| Crypto accelerators | Intel QAT, AMD CCP, ARM crypto (future) | HIL | L |
| NPU / DSP | Intel VPU/NPU, AMD XDNA; class driver + firmware | HIL | XL |

### Wave 8 — long tail and compatibility

Class-driven, best-effort, each listed with tier:

- Printers (USB/IPP/ESC-POS), scanners (USB/class 6), IR receivers, TV tuners, MIDI, joysticks/gamepads (HID), VR HMDs (USB HID + display where applicable), haptics.
- Sensors: ambient light, accelerometer, gyro (HID sensors / I2C), fan controllers, LED controllers, e-ink panels.
- Legacy: parallel port, serial multi-port, PS/2 variants, PC speaker (existing), gameport if demanded.
- Docks/docking stations: USB-C/Thunderbolt alt-mode basics, power delivery status.
- Storage oddities: memory-card readers (USB class), RAID HBAs in JBOD mode only (no proprietary RAID metadata), tape (best-effort read).

**Exit:** every item is either a T1+ module or explicitly documented as unsupported with the reason.

---

## 7. Real-hardware program (HIL)

Without real machines the plan cannot claim "real systems". Program:

1. **Reference machine set** (minimum):
   - Modern Intel laptop (NVMe + xHCI + HDA + Intel Ethernet/WiFi + I2C-HID touchpad + Intel display).
   - AMD desktop (AHCI/NVMe + Realtek or Intel NIC + AMD display + USB audio).
   - An older BIOS/UEFI machine for legacy USB/AHCI quirks.
   - A server-class box (multi-socket/NUMA, IPMI optional) when available.
2. **Test procedure per driver:** boot signed dev-key image from an internal disk or USB stick, run the driver's smoke command (registered in `cmd.dtbase`), capture serial log, record result in the driver README with date, machine model, firmware version, and image commit.
3. **Evidence discipline:** CI logs for QEMU; for HIL, the attached log snippet/time-stamped record. No claim from compile success alone.
4. **Regression:** before release gates, the reference set runs the matrix boot-to-desktop test.

---

## 8. Verification matrix

| Surface | Tool | Gate |
|---|---|---|
| Boot core paths (ATA, AHCI, NVMe, USB) | QEMU configs per controller | every change to boot core |
| ABI v3 loader (bundles, member sig, caps, metadata) | QEMU negative tests | every loader change |
| Handoff (core → module, failed handoff) | QEMU injection | every storage/USB module |
| Driver smoke tests | `scripts/test_qemu_driver_matrix.py` | per driver PR |
| Hotplug / suspend / resume | QEMU + HIL | Wave 2+ modules |
| Descriptor/table parsers | host fuzz harness | continuous |
| Real hardware | HIL procedure | release gate (T2), periodic (T3) |
| Existing regressions | `scripts/test_qemu_*`, `usersep test`, POSIX suite | unchanged baseline |

QEMU configuration targets (minimum): `q35` AHCI root, `nvme` root, `ide` root, `virtio-blk` root, `qemu-xhci` + `usb-storage` live boot, `ich9-usb-ehci1`, `e1000e`/`e1000`/`rtl8139` NICs, `hda`/`virtio-snd`, `virtio-gpu`/`qxl`/`VGA`, `virtio-input`, `ich9-usb-uhci`.

---

## 9. Security model updates

- **Trust boundary (unchanged):** signed modules are trusted Ring-0 kernel code, not sandboxed. ABI v3 capability bits are least-privilege declarations enforced at import resolution; they restrict accidents and reduce the surface a module *needs*, not a hostile signed module.
- **Boot core as minimal trusted set:** size-capped allowlist, no IRQ/DMA, polled, with strict bounds-checked parsers and tick deadlines. It parses hardware descriptors (USB pre-userland) before any userland exists — fuzzed and fail-closed.
- **DMA isolation:** IOMMU domains per device when hardware supports it; without IOMMU, DMA is trusted and documented.
- **Firmware:** signed, domain-separated manifest; never unsigned; loaded only through `CAP_FIRMWARE` imports.
- **Handoff:** only boot-core `replaceable` entries can be taken over; kernel owns the registry state transition.
- **Unload safety:** kernel refuses unload with live IRQs/DMA/devices; `remove`/quiesce is mandatory.
- **Updates:** driver modules are signed by the Creator key; a compromised driver key is equivalent to a kernel compromise and is treated as such in `docs/SECURITY_MODEL.md`.
- **Docs:** `docs/DRIVER_ABI.md` gets the v3 contract; `docs/SECURITY_MODEL.md` gets the updated boot-core and IOMMU paragraphs; the "trusted kernel code, not sandboxed" statement remains explicit.

---

## 10. Governance and compatibility

### 10.1 ABI policy

- Major versions are additive within a release cycle; older accepted majors stay loadable until the deprecation note is published one release ahead.
- ABI major 0 (legacy fixtures) retirement is tracked residual work; the loader still accepts it today.
- ABI v2 accepted through Wave 2; v3 is the target for all new drivers.
- Any ksym add/remove/rename is an ABI change and documented in `docs/DRIVER_ABI.md`.

### 10.2 Category registry

- Existing 1113-entry registry stays; new IDs appended by `scripts/apdrvb_registry.py`, never reused.
- Bundle staging (`build/mkaegisfs_disk`) picks up new category bundles automatically; no kernel boot table.
- Driver bundles remain the unit of packing/signing; the bundle signature covers members.

### 10.3 Command and policy surface

- New shell commands (`devices`, `drvctl`, driver-specific test commands) are records in `/System/CLI/cmd.dtbase` generated through `scripts/generate_cmd_dtbase.py` — never hardcoded match arms, per `AGENTS.md`.
- Driver policy data (allowlists, quirk tables where they can be data) lives in system files rather than embedded constants where practical.

### 10.4 Architecture portability

The driver model is bus-based (`BusKind` + match tables). ARM64 later adds `BusKind::DeviceTree`, FDT parsing, and GIC instead of IOAPIC; match/ops/lifecycle stay the same. Nothing in ABI v3 assumes x86 beyond the relocation/injection format already used by APDRV.

### 10.5 Licensing and sources

Drivers are original Rust implementations from public specifications/datasheets. Each driver README records the spec references; no GPL kernel source is copied. Where a vendor requires a license for register documentation, the driver notes the restriction and its verification tier.

---

## 11. Milestones and acceptance

| Milestone | Content | Acceptance |
|---|---|---|
| **M0 — ABI v3 + SDK** | ABI v3 descriptor, cap matrix, device handles, IRQ/MSI, DMA map, firmware loader stub, SDK crate, matrix harness | Two signed v3 modules load, bind, take an IRQ, do DMA, unload cleanly in QEMU; negative tests pass; ABI 0 retirement tracked (not yet removed) |
| **M1 — Boot core + handoff** | `bootcore_*` units, block ops vtable, handoff, residency CI check, `installed` profile | QEMU boots from AHCI, NVMe, IDE roots via boot core; `virtio-blk`/AHCI module takeover passes; failed-handoff test passes |
| **M2 — Virtio wave** | All Wave 1 drivers | All QEMU smoke tests green; boot from virtio-blk |
| **M3 — Live USB** | `bootcore_usb` (xHCI, EHCI, hub, BOT), `live` profile; full USB storage + xHCI stack | QEMU live boot from USB stick; handoff to USB module; xHCI keyboard works after handoff |
| **M4 — Everyday peripherals** | Full storage, input, audio, console, wired network (Waves 2–4) | Real laptop boots: NVMe root, USB keyboard/mouse, touchpad, audio, wired Ethernet — all module-backed with tier recorded |
| **M5 — Display 2D** | Display model + Wave 5 drivers | Native modeset on QEMU and one Intel + one AMD machine |
| **M6 — Platform/power** | ACPI/AML, thermal, battery, sensors, TPM (partial as available) | Laptop reports battery/thermal/lid, suspend/resume cycle proven on reference laptop |
| **M7 — Wireless/camera/accelerators** | Wave 7 | WiFi association + WPA2 on one real card; UVC camera frames; HIL records per driver |
| **M8 — Long tail** | Wave 8 | Every long-tail item T1+ or explicitly unsupported with reason |

---

## 12. Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| ABI v3 sprawl or premature freezing | Forces churn across drivers | Land once in Phase 0, versioned metadata; keep v2 loading; only extend through `caps_hi`/descriptor version |
| Boot core regrows into a driver | Violates residency policy | Allowlist + size-budget CI gate; handoff tests; deletion rule for replaced compiled-in drivers |
| Handoff corrupts a mounted root | Boot instability | Quiesce + drain + atomic repoint + rollback; core stays as fallback; QEMU injection tests before merge |
| Real-hardware access limited | Claims outrun evidence | Tier system with explicit T0; matrix refuses "supported" without T2; plan states QEMU-only limits |
| USB/ACPI parsers attacked pre-userland | Pre-auth kernel compromise | Bounds-checked parsers, tick deadlines, fail-closed, fuzzing |
| Firmware licensing/redistribution | Bundles unusable | Loader accepts user-supplied signed firmware; don't redistribute vendor blobs without permission |
| GPU scope explosion | Schedule slip | 2D modeset only; command submission stays in existing 3D staging work |
| Driver count vs. maintenance | Untested code rots | Per-family modules, generated coverage doc, tier demotion if HIL stops passing |

---

## 13. Open decisions

1. **HIL machine availability** — which reference machines can the project actually keep for T2/T3 testing? This determines when "real systems" claims become possible.
2. **WiFi depth** — full WPA3/enterprise or WPA2-PSK first? This splits Wave 7 into its own design doc either way.
3. **ACPI AML placement** — kernel service vs. service module; affects the `acpi_*` import surface and boot ordering.
4. **Legacy USB hosts** — support UHCI/OHCI, or declare them unsupported and keep the boot core to xHCI/EHCI? (Plan assumes support unless cut.)
5. **GPU 3D boundary** — confirm 2D-only in this plan while IGD/AMD/NVIDIA compute staging proceeds separately.
6. **ARM64 timing** — defer device-tree driver bring-up until x86 waves are underway, or start the bus abstraction earlier?
7. **Vendor firmware redistribution** — allowed only when license permits, or always user-supplied? Affects firmware bundle contents.
8. **Boot-core size ceiling** — approve the initial cap once the boot-core units are written and measured.

---

## 14. Appendix — proposed new kernel import surface (ABI v3)

Names are illustrative until Phase 0 freezes them; every one is gated by a capability from §4.2.

| Import | Signature (extern "C") | Capability |
|---|---|---|
| `dev_get_bar` | `fn(handle: u32, idx: u32, *mut u64) -> i32` | `PCI` / `USB` |
| `dev_get_irq` | `fn(handle: u32, *mut u32) -> i32` | `PCI` |
| `dev_get_id` | `fn(handle: u32, *mut u8) -> i32` | `PCI` / `USB` |
| `irq_alloc_msi` | `fn(handle: u32, count: u32, *mut u16) -> i32` | `IRQ` |
| `irq_alloc_msix` | `fn(handle: u32, count: u32, *mut u32) -> i32` | `IRQ` |
| `irq_register` | `fn(vector: u32, handler: extern "C" fn(*mut c_void), ctx: *mut c_void) -> i32` | `IRQ` |
| `irq_unregister` | `fn(vector: u32)` | `IRQ` |
| `irq_ack` | `fn(vector: u32)` | `IRQ` |
| `dma_map` | `fn(phys: u64, len: u64, dir: u32) -> u64` | `DMA_MAP` |
| `dma_unmap` | `fn(dma_addr: u64, len: u64, dir: u32)` | `DMA_MAP` |
| `request_firmware` | `fn(name: *const u8, *mut *const u8, *mut usize) -> i32` | `FIRMWARE` |
| `release_firmware` | `fn(ptr: *const u8)` | `FIRMWARE` |
| `blk_register` | `fn(ops: *const BlockOpsV1, ctx: *mut c_void, *mut u32) -> i32` | `BLOCK` |
| `blk_unregister` | `fn(handle: u32) -> i32` | `BLOCK` |
| `fs_register` | `fn(ops: *const FsOpsV1, *mut u32) -> i32` | `FS` |
| `input_register` | `fn(ops: *const InputOpsV1, *mut u32) -> i32` | `INPUT` |
| `audio_pcm_register` | `fn(ops: *const AudioOpsV1, *mut u32) -> i32` | `AUDIO` |
| `display_register` | `fn(ops: *const DisplayOpsV1, *mut u32) -> i32` | `DISPLAY` |
| `power_register` | `fn(ops: *const PowerOpsV1, *mut u32) -> i32` | `POWER` |
| `wlan_register` | `fn(ops: *const WlanOpsV1, *mut u32) -> i32` | `WIRELESS` |
| `accel_register` | `fn(ops: *const AccelOpsV1, *mut u32) -> i32` | `ACCEL` |

All ops tables are `#[repr(C)]` function-pointer structs with explicit size/version fields, mirroring the way `BlockOpsV1` supports handoff. No kernel pointers or Rust trait objects cross the ABI.
