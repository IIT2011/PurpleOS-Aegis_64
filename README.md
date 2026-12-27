<p align="center">
  <img src="assets/branding/1797158454175~2.jpg" alt="Purple OS Logo" width="260" />
</p>

<h1 align="center">Purple OS / Aegis64</h1>

> 3D GPU acceleration is difficult to implement and is progressing slowly because I’m developing Purple OS on my own, though vibe-coded, it's slow.

> [!WARNING]
> **Active Development Warning:**
> Purple OS and the Aegis64 kernel are under heavy active development. System architectures, driver ABIs, memory layouts, and filesystem formats are subject to frequent changes. Not intended for production use.

---

**Purple OS** is an independent, native-first 64-bit operating system engineered from scratch in **pure bare-metal Rust** (`#![no_std]`, `#![no_main]`, `target = "x86_64-unknown-none"`, with a freestanding Rust runtime and selected no-std dependencies).

Its core kernel is **Aegis64**, its multi-core scheduler is **AegisSched_64**, its mounted native filesystem is **AegisFS** (codename **AegisFS64V4**; unified v2/v3/v4 driver, current format v4), its modular driver package architecture is **APDRV v3**, its hardware discovery system is **PurpleDetect**, and its cryptographic boot verification system is **AegisDetect**.

**New readers start here:** [`docs/SYSTEM_OVERVIEW.md`](docs/SYSTEM_OVERVIEW.md) explains the whole system — boot chain, kernel architecture, AegisFS, apps, drivers/driver ABI, networking/TLS, ZYRIX, security model, and build/test workflows.

**Current status:** AegisFS v4 — Locked In (see [AegisFS contract](docs/AEGISFS_V3_CONTRACT.md)). Application sources live in category sibling repositories (**PurpleOS-Aegis64-SysApps** for system apps and `purple-ui-kit`, **PurpleOS-Aegis64-Office** for `purple-edit`/`purple-viewer`, plus Browsers, Media, Development, Graphics, Internet, and Games); this repo holds the OS, interfaces, and packaged artifacts only (see [Repository layout](docs/APP_REPOSITORY_SEPARATION.md)). The Firefox/Gecko port is canonical in the applications repo and remains frozen at the FreeType font-list wall — it does not build end-to-end yet. **ZYRIX** (the package manager) kernel implementation has landed (`src/zyrix/`, behind the default-on `zyrix-kernel` feature; AegisDetect remains sole trust authority). The network stack gained TCP streams and a TLS client implementation (`src/net/tcp.rs`, `tls*.rs`, `sha512.rs`). APDRV drivers now stage as category bundles (`.apdrvb`) when present, with individual `.apdrv` fallback.

The December 2026 working tree adds **Aegis3D** (a hardware-independent graphics substrate with a verified software backend, Virtio-GPU 2D, and Intel/Adreno bring-up primitives), the **rust-glass** kernel desktop toolkit and **Glassy Engine** fluid subengines (`action_fluid`, `snap_fluid`, `surface_glass`, `tray_fluid`), the **`purple-net` userspace networking engine** (TLS 1.2/1.3, HTTP/1.1, HTTP/2, HTTP/3/QUIC, WebSocket), kernel **IPv6/NDP**, the **Voidgate** firewall with built-in fallback (`src/net/voidgate_builtin.rs`, `src/net/firewall.rs`), **AegisFS v4** extensions (block read cache, CRC32 block checksums, FDE/filename encryption, billion-scale sparse inode tree, xattr/ACLs), **boot mode & hardware environment detection** (`src/kernel/boot_mode.rs`), **VMware Guest Tools / backdoor** (`src/drivers/vmware_tools.rs` + 4 APDRV modules), expanded **Wi-Fi (90 modules) / Ethernet (`r8169`, `igc`, `usb-net`) / Platform (`amd-platform`, `intel-vmd`, `i2c-hid`, `hda-codecs`, `gpu-modeset`) / Bluetooth** driver modules, a **Live USB ISO builder** (`scripts/build_live_usb_iso.py`), and the **kernel stress-testing suite** (`src/kernel/stress.rs`). See [STATUS.md](STATUS.md) for the dated record.

## Screenshots

| Purple OS Desktop | Dock Hover Magnification |
| :---: | :---: |
| ![Purple OS Desktop](build/screenshots/purple-desktop.png) | ![Purple OS Dock Hover](build/screenshots/purple-desktop-hover.png) |

| First-Run Setup & Session PIN Lock Screen | Desktop with Global Menu Bar & Dock |
| :---: | :---: |
| ![Purple OS First-Run PIN Lock Screen](screenshots/aegis3d_virtio_desktop_final.png) | ![Purple OS Desktop with Global Menu Bar](screenshots/stdprobe_launch.png) |

| Purple VLC Media Player |
| :---: |
| ![Purple VLC Media Player on Purple OS](build/screenshots/purple_vlc_player.png) |

---


### ZYRIX package manager (kernel landed 2026-12-16)

[ZYRIX](docs/ZYRIX_IMPLEMENTATION_PLAN.md) is the PurpleOS package manager (package identity/versioning, metadata, dependency constraints, install/remove transactions on top of AegisFS + AegisDetect). Phase 0 discovery ([gap analysis](docs/ZYRIX_PHASE0_DISCOVERY.md), gaps G-1…G-14) is complete and the **kernel implementation has landed** (`src/zyrix/`, default-on `zyrix-kernel` feature): ZMET metadata, ZIDX1 repo indexes, ZPYDB1 generation DBs, resolver, transaction FSM, and dispatch via `SYS_ZYRIX_DISPATCH (0x111f)` — formats in [`docs/ZYRIX_FORMATS.md`](docs/ZYRIX_FORMATS.md). AegisDetect remains the sole trust authority — ZYRIX adds no parallel trust root — and capabilities AegisFS does not prove (e.g. atomic rename) are honestly-labelled fallbacks, never simulated as atomic. The Package Center GUI is future work in the applications repository; the kernel dispatch + shell verbs are the live surface today. Full system map: [`docs/SYSTEM_OVERVIEW.md`](docs/SYSTEM_OVERVIEW.md); security model: [`docs/SECURITY_MODEL.md`](docs/SECURITY_MODEL.md).

## 1. Architectural Overview

```
+--------------------------------------------------------------------------+
|                       AegisShell 2.0 (User Console)                      |
+--------------------------------------------------------------------------+
|          AegisFS v4 (Filesystem)  |  APAPP Subsystem (Applications)     |
+--------------------------------------------------------------------------+
|   APDRV v3 Dynamic Kernel Modules (W^X Enforced, Hardware PCI Matching)   |
|  [e1000] [r8139] [xhci] [hdaudio] [bochs_gpu] [gpu-intel/amd/nvidia]     |
+--------------------------------------------------------------------------+
|      rust-glass Desktop UI | Aegis3D graphics substrate    |
+--------------------------------------------------------------------------+
|   AegisSched_64 (Preemptive Multi-Core Scheduler, 4 Priority Tiers)       |
+--------------------------------------------------------------------------+
|   SMP Engine (ACPI MADT Enumeration, APIC IPIs)        |
+--------------------------------------------------------------------------+
|   VMM (4-Level Paging, CR0.WP, W^X)  |  PMM (Dual-Bitmap Frame Allocator)|
+--------------------------------------------------------------------------+
|                  x86-64 Long Mode Bare-Metal Hardware                     |
+--------------------------------------------------------------------------+
```

### Key Subsystems

- **Pure Bare-Metal Rust:** Built entirely in Rust 2021 Edition for `x86_64-unknown-none` with custom memory allocators, interrupt service routines, and hardware drivers.
- **Physical Memory Management (PMM):** Dynamically sized dual bitmap allocator (placed in low usable RAM below 4 GiB, 0 bytes `.bss` bloat) managing up to **192 GiB** (`0x30_0000_0000`) of physical address space in 4 KiB frames with UEFI memory map parsing, `< 4 GiB` DMA allocation support (`alloc_frames_below`), ACPI `SRAT` NUMA node awareness (`src/mm/numa.rs`), and lazy heap-backed `zram` RLE page compression (`src/mm/zram.rs`).
- **Virtual Memory Management (VMM):** 4-level paging (`PML4`, `PDPT`, `PD`, `PT`) supporting 2 MiB huge pages (`map_huge_page_2m`), automatic `extend_identity_map()` above 4 GiB (1 GiB huge pages when `PDPE1GB` is supported, 2 MiB fallback), canonical address validation, and strict $W \oplus X$ (Write XOR Execute) memory protection with supervisor `CR0.WP` enforcement.
- **Symmetric Multiprocessing (SMP):** ACPI MADT topology discovery, real-mode AP trampoline bootstrap (`smp_trampoline.s`), INIT/SIPI inter-processor interrupts, cache-affine work-stealing across online cores, and `hlt()` idle power management (`AegisShell::run` sleeps via `task::sleep(1)` when idle).
- **Topology-Aware Multi-Core Scheduler (AegisSched_64 & `topology_sched`):** Four priority tiers (`IDLE`, `LOW`, `NORMAL`, `HIGH`), `CPUID.1AH` hybrid P-core/E-core and `CPUID.0BH` SMT/LLC topology discovery (`src/kernel/topology_sched.rs`), and live-swappable `sched-ext`-style policies (`Balanced`, `GamingLowLatency`, `ThroughputBatch`, `PowerSave`).
- **Advanced Kernel Subsystems:** Lockless Read-Copy-Update (`src/sync/rcu.rs`), `io_uring`-style async SQ/CQ ring & registered DMA buffers (`src/kernel/io_ring.rs`), verified sandboxed in-kernel eBPF bytecode VM (`src/kernel/ebpf.rs`), VMX/SVM hypervisor & ACPI `DMAR` VT-d IOMMU isolation (`src/kernel/hypervisor.rs`, `src/drivers/iommu.rs`), cgroup/namespace container limits (`src/kernel/containers.rs`), and live kernel patching + watchdog + `kdump` panic snapshots (`src/kernel/livepatch.rs`).
- **Aegis3D Graphics Substrate:** Hardware-independent GPU resource/command/fence model (`drivers-modules/aegis3d`, kernel adapter `src/drivers/aegis3d.rs`), deterministic software rasterizer, shader IR + validator, Vulkan-free native ABI (`docs/AEGIS3D_ABI.md`), compositor contract, and Intel GGTT/Adreno PM4/Virtio-GPU transport primitives. Ring-3 clients use the native GPU syscall `0x1008` (Aegis3D opcodes `0x20..0x2d`). See [Aegis3D Architecture](docs/AEGIS3D_ARCHITECTURE.md).
- **Kernel Desktop UI (rust-glass):** The vendored `third_party/rust-glass` toolkit and `purple-glass` Aegis64 adapter render the top bar, desktop information card, lock-screen foreground and shared rounded-glass primitive into the compositor back buffer (`src/ui/`). It is `no_std` + `alloc`, uses a software ARGB8888 renderer with damage tracking, and embeds Inter for text. See `KERNEL_UI_GUIDE.md` in that tree.
- **Userspace Networking (`purple-net`):** Ring-3-ready networking engine in `sdk/aegis-sdk/libraries/purple-net/` with TLS 1.2/1.3, HTTP/1.1, HTTP/2 + HPACK, HTTP/3 + QUIC v1 + QPACK, WebSocket and a service core with caller identity, session ownership and quotas. The `netd` example exposes it over POSIX sockets. See [Userspace networking](docs/USERSPACE_NETWORKING.md).
- **Voidgate Service Firewall:** Policy/conntrack/ratelimit/logging/persistence engine built as signed `.apsvc` service modules (`services-modules/voidgate/`), dispatched by the kernel service registry (`src/kernel/sys_services.rs`) with Category-12 control syscalls under `PURPLE_CAP_NET_ADMIN`. Includes the built-in stateful fallback (`src/net/voidgate_builtin.rs`) and packet filter (`src/net/firewall.rs`) when no external signed `.apsvc` overrides `voidgate.core`. See [Voidgate design](docs/VOIDGATE_FIREWALL_DESIGN.md).
- **Driver Model v3:** ABI v3 metadata/match tables, device handles, IRQ/MSI-X, DMA mapping, signed firmware, block operations vtable and a driver SDK (`drivers-modules/sdk/`), plus the first Wave 1 drivers `virtio-blk` and `virtio-net`. See [Driver expansion plan](docs/DRIVER_EXPANSION_PLAN.md) and [Driver ABI](docs/DRIVER_ABI.md).
- **Integrity Checks (AegisDetect):** RSA-2048 signature verification for supported signed payloads and SHA-256 checks for the configured storage manifest. After boot verification passes, `src/main.rs` promotes AegisFS to writable mode for persistent PIN enrollment and user preferences.
- **UEFI Loader (`boot/uefi/main.rs`):** Verifies the signed kernel on AegisFS and loads ELF segments at `0x101000`, with automatic high-memory staging and post-`ExitBootServices` relocation if Boot Services occupy `0x800000+`.
- **Native Filesystem (AegisFS, unified driver `src/fs/aegisfs_v4.rs`):** GPT-backed volumes with 4096-byte blocks, journaled durability, snapshots and LZSS compression (v3), and 64-bit block addressing supporting 64 TiB volumes / 8 TiB files (v4, builder `--format v4`). The boot loader reads v2/v3/v4. See [AegisFS contract](docs/AEGISFS_V3_CONTRACT.md).
- **Fast Hardware Syscalls:** MSR-based `SYSCALL`/`SYSRET` handler (`EFER.SCE`, `STAR`, `LSTAR`, `SFMASK`) with user pointer validation.

---

## 2. Authentic Hardware Drivers & 3D Acceleration

The kernel implements native hardware drivers in Rust. Linux drivers and hardware documentation serve as implementation references.

Boot and `lspci` show bus, slot, function, a device name when known, and the
raw PCI IDs. The APDRV boot log shows which package provided each loaded module.
See [Testing](TESTING.md) for the matching test.

### Network Controllers
- **Intel 82540EM Gigabit Ethernet (`drivers-modules/e1000/`):** APDRV module (the compiled-in copy is gone) with the MMIO register map (`CTRL`, `STATUS`, `EERD`, `RCTL`, `TCTL`, `TIPG`), EEPROM MAC address reading via `EERD`, and coherent DMA ring buffers (32 RX / 32 TX descriptors).
- **Realtek RTL8139 Fast Ethernet (`src/drivers/rtl8139.rs`, `drivers-modules/rtl8139/`):** Port I/O register architecture (`CR`, `CAPR`, `CBA`, `TSD`), 8 KiB continuous RX DMA ring buffer, 4 TX descriptor ring, and CAPR erratum compensation. The compiled-in driver remains as fallback; the APDRV module is the genuine migration.
- **Virtio-Net (`drivers-modules/virtio-net/`):** Modern Virtio-PCI network driver packaged as an APDRV module and exercised by `scripts/test_qemu_virtio_drivers.py`.
- **Realtek `r8169` & Intel `igc` (`drivers-modules/r8169/`, `drivers-modules/igc/`):** APDRV ABI v2 PCIe Ethernet drivers for RTL8111/8168 (1GbE), RTL8125 (2.5GbE), RTL8126 (5GbE), Intel I225/I226, and Killer E3100/E3100G (2.5GbE), plus USB Ethernet (`drivers-modules/usb-net/`).
- **Wi-Fi & Bluetooth:** Kernel 802.11 facade (`src/drivers/wlan.rs`) with **56 Intel/Killer `iwlwifi`** and **34 Realtek `rtlwifi`** APDRV modules packaged in `build/drivers_apdrv/WiFi.apdrvb`, plus **32 USB Bluetooth** scaffolds (`drivers-modules/btintel/`, `drivers-modules/btrtl/`).
- **VMware Integration (`src/drivers/vmware_tools.rs`, `drivers-modules/vmware-*/`):** Pure-Rust VMware I/O backdoor (`0x5658`, magic `0x564D5868`), `vmmouse` absolute pointer, `RPCI`/`TCLO` guest RPC (host time sync, clipboard, auto-resize), and 4 APDRV modules: `vmware-vmmouse`, `vmware-pvscsi`, `vmware-vmxnet3`, and `vmware-guest`.
- **Platform & Laptop Support:** `amd-platform` (AMD-Vi IOMMU, FCH SMBus, OHCI, CPPC), `intel-vmd` (VMD PCIe NVMe bridge), `i2c-hid` (DesignWare I2C Precision Touchpads), `hda-codecs` (Intel HDA / AMD Azalia codec routing), `gpu-modeset` (Intel Gen5–Xe2 & AMD GCN/RDNA backlight/modesetting), and `intel-gpu-3d`.

### Audio & USB Subsystems
- **Audio (`src/drivers/audio*.rs`):** One PCM facade over native backends - Intel HDA (full controller state machine, CORB/RIRB DMA rings, codec verb dispatch), AC'97 (ICH/SiS/nForce/AMD/Ali/VIA), Virtio-Sound, Ensoniq ES1370 and Sound Blaster 16 with 8237 DMA. Each backend probes its controller, registers it with PurpleDetect and falls back in priority order; see [Audio drivers](docs/AUDIO_DRIVERS.md).
- **xHCI USB 3.0 Host Controller (`src/drivers/usb.rs`):** Capability/Operational MMIO register maps, `HCRST` reset, Device Context Base Address Array (DCBAA), 64-entry TRB command ring with cycle toggle, and doorbell register signaling.

### Display & Modesetting
- **Bochs / QEMU DRM Video (`src/drivers/gpu.rs`):** VBE Dispi 1024x768 @ 32bpp modesetting via ports `0x1CE`/`0x1CF`, PCI BAR0 16 MiB VRAM binding (`0xFD000000`), hardware double-buffering page-flipping (`VBE_DISPI_INDEX_Y_OFFSET`), 2D solid rect fill, and linear framebuffer fallback.
- **Virtio-GPU (`src/drivers/virtio_gpu.rs`, `drivers-modules/aegis3d/src/virtio_3d.rs`):** Modern Virtio-PCI transport, control queue and 2D resource scanout, plus the Virgl 3D path: capset query, 3D context, 3D resources and transfers, `SUBMIT_3D`, and the complete Virgl command encoder with TGSI shaders lowered from the Aegis3D IR. The kernel reports `gpu-3d` only after a submitted clear is read back with the expected pixel. Live 1280x800 2D scanout was verified with QEMU 11.1.4 (including a `virtio-gpu-gl-pci` boot on 2026-12-17); the Virgl clear probe did not reach the resource on the current headless host, so the 2D backend is reported. The Virgl stream itself is validated on the host against virglrenderer 1.3.0 (`scripts/test_virgl_vtest.py`).

### Graphics status

- **Aegis3D (`drivers-modules/aegis3d`, `src/drivers/aegis3d.rs`):** An independent graphics substrate: capability/device identity, bounded GPU virtual memory and buffer manager, typed command buffers with validation and fences, per-context surfaces/pipelines/recovery, shader IR + validator + reference executor, deterministic software rasterizer, Intel GGTT/forcewake, Adreno PM4 bring-up gating, Virtio-GPU, and a compositor contract. The verified backend today is the software rasterizer; no hardware 3D claim is made without a measured render. See [Aegis3D Architecture](docs/AEGIS3D_ARCHITECTURE.md), [Aegis3D ABI](docs/AEGIS3D_ABI.md) and [provenance](docs/AEGIS3D_PROVENANCE.md).
- **Desktop:** The software compositor supports damage-based redraws, cursor and window movement, and Bochs VBE mode changes. Terminal, Purple Files, and Purple Settings (sources in the applications repository, see Repository layout below) opened together in QEMU with hardware 3D unavailable. The top bar, desktop information card, lock-screen foreground and shared rounded-glass primitive now render through the vendored rust-glass toolkit (`src/ui/`, `third_party/rust-glass`).
- **Intel Iris Xe (`8086:46a6`):** PCI passthrough, render forcewake, and a reversible GGTT entry readback were verified on a physical Alder Lake-P iGPU. The graphics-aperture memory test is implemented and awaiting a hardware result. Render-context submission, GPU completion, and hardware drawing are pending.
- **AMD Radeon:** PCI detection and initial PM4 packet and ring staging code exist. Generation-specific initialization and verified hardware submission are pending.
- **NVIDIA:** Experimental submission code exists. Hardware rendering has not been verified.

Use `gpu3d` in Purple Terminal to see the guest's current graphics status. See [Testing](TESTING.md) for the passthrough procedure and [Driver Support](docs/PURPLE_OS_DRIVER_SUPPORT_MATRIX.md) for the support matrix.

When no verified hardware 3D queue is ready, Purple Desktop and Purple Settings
keep blur, shadows, and translucent surfaces through the CPU software
compositor. Intel and AMD command submission and rendered output are still in
bring-up; forcewake or memory-aperture readback alone does not count as 3D
acceleration.

---

## 3. APDRV v3 Native Module Subsystem

The native driver package format (**APDRV v3**) packages kernel extensions into packed binary modules with cryptographic verification and $W \oplus X$ memory protection:

- **Specification:** [docs/APDRV_FORMAT_SPECIFICATION.md](docs/APDRV_FORMAT_SPECIFICATION.md)
- **Header:** 240-byte packed header (`APDRV100` magic, module metadata, section offsets, hardware PCI IDs).
- **Execution:** Modules contain genuine x86-64 machine code (`entry_init`, `entry_fini`, `entry_probe`, `entry_ioctl`) with relocations resolved against the kernel symbol table (`KSYM`).
- **GPU category:** `gpu.apdrv` can contain `igd.apdrv` and `amdrdn.apdrv`. Each matched module is authenticated before loading. The fixture builder emits test modules and the development disk can still use its legacy Bochs package.
- **Example package names:**
  - `e1000.apdrv`, `r8139.apdrv`, `xhci.apdrv`, `hdaudio.apdrv`, `bochs_gpu.apdrv`
  - `Storage.apdrv`, `Network.apdrv`, `WiFi.apdrv`, `USB.apdrv`, `Audio.apdrv`, `Graphics.apdrv`, `Input.apdrv`, `Bluetooth.apdrv`, `Camera.apdrv`
- **Driver ABI v3 foundation (2026-12-16):** APDRV metadata/match tables, device handles, IRQ/MSI-X plumbing, DMA mapping, signed firmware loading, a block-operations vtable and a driver SDK (`drivers-modules/sdk/`). The first Wave 1 drivers are `virtio-blk` and `virtio-net`, runtime-tested with `scripts/test_qemu_virtio_drivers.py`. See [Driver expansion plan](docs/DRIVER_EXPANSION_PLAN.md) and [Driver ABI](docs/DRIVER_ABI.md).

---

## 4. Building and Running

### Prerequisites
- **Rust Toolchain:** Stable or Nightly with `x86_64-unknown-none` target:
  ```bash
  rustup target add x86_64-unknown-none x86_64-unknown-uefi
  cargo install cargo-binutils
  rustup component add llvm-tools-preview
  ```
- **QEMU Emulator:** `qemu-system-x86_64`
- **Python 3.10+** (for APDRV module packaging scripts)

### Build and boot

Build the kernel for `x86_64-unknown-none`, then follow the
[boot trust guide](docs/AEGISDETECT_BOOT_TRUST.md) to sign the kernel, stage it
under `/System/Kernel`, and package the UEFI disk. Attach that disk to a QEMU
machine with x86-64 UEFI firmware. The firmware starts AegisX64 from the EFI
System Partition, and AegisX64 reads and verifies the kernel on AegisFS.

Purple Desktop starts automatically when the kernel finds an active framebuffer.
The Purple Bar and Purple Dock render over the wallpaper, and AegisShell stays
available over serial. The system disk builder stages the bundled fonts on
AegisFS. The desktop uses compiled Inter Regular and Bold glyph coverage.
Regenerate the coverage with `python scripts/generate_inter_font.py`.

To build a UEFI-bootable Live USB ISO and raw GPT USB image:
```bash
python3 scripts/build_live_usb_iso.py
```

Boot environment detection (`src/kernel/boot_mode.rs`) automatically distinguishes
`LiveUsb` vs. `InstalledSystem` and `RealHardware` vs. `VMware` / `Qemu` /
`VirtualMachine`.


### Repository layout (OS vs. Applications)

| Repository | Contents |
|---|---|
| **This repo** (`PurpleOS-Aegis_64`, branch `Aegis_Purple`) | Kernel, bootloader, drivers, filesystems, security/trust, GUI ABI/SDK interfaces, build/packaging infrastructure, packaged `.apapplication` artifacts |
| **PurpleOS-Aegis64-SysApps** & **PurpleOS-Aegis64-Office** (sibling checkouts) | Canonical source for `purple-ui-kit`, Purple Terminal, Purple Files, Purple Settings, Purple Monitor (`SysApps`), and Purple Edit / Purple Viewer (`Office`) |

Supported layout is two sibling checkouts. Build/sign/stage scripts resolve application sources from `$PURPLE_APPS_DIR` (default `../PurpleOS-Aegis64-SysApps/applications`). Full policy, classification, and contributor workflow: [APP_REPOSITORY_SEPARATION.md](docs/APP_REPOSITORY_SEPARATION.md). Never reintroduce application source trees into this repository.

The kernel desktop UI toolkit is vendored at `third_party/rust-glass` (the upstream rust-glass framework by Mohammad/MasterKPG plus the `purple-glass` Aegis64 adapter and kernel backends). The compositor integration is in `src/ui/`; usage and port details are in that tree's `KERNEL_UI_GUIDE.md` and `PURPLE_PORT.md`.

### Desktop capabilities and current limits

The native desktop includes four named workspaces, a searchable app menu, a
running-app dock, notifications, clipboard history, Focus Mode, window
overview, screenshot capture, and per-app workspace rules. Purple Settings
controls appearance, wallpaper, dock pins, accessibility, display, audio,
power, app permissions, and user preferences. **Purple Monitor** (`purple.monitor`,
in the applications repository, `applications/purple-monitor/`) provides a native Live Aero glass System Monitor
& Task Manager launched from the Dock, featuring dynamic refresh-rate (`X` FPS)
damped animations, 270-degree radial gauges, 60-sample scrolling sparklines,
per-core P/E topology bars, searchable/sortable process management (Pause,
Resume, End Task), and live `sched-ext` scheduler policy switching. The desktop visual presets are
**Obsidian Minimal** and **Aurora Amethyst**, with lavender light and amethyst
dark modes, cursor choices, optional compact clock/memory widgets, and reduced
motion. Workspaces add small color accents to the selected wallpaper; Main
keeps the wallpaper unmodified. See [Desktop feature foundations](docs/DESKTOP_FEATURE_FOUNDATIONS.md)
for the feature inventory and limitations, [Desktop visual architecture](docs/DESKTOP_VISUAL_ARCHITECTURE.md)
for the compositor and settings data flow, and [Purple Desktop UI specification](docs/PURPLE_DESKTOP_UI_SPECIFICATION.md)
for the design and implemented behavior.

Settings are stored per profile in `/Users/<local-user>/desktop.prefs` when
the filesystem is writable. A read-only boot keeps preference changes only for
the current session. The desktop is rendered by the software compositor; the
visual features do not require 3D acceleration. Hardware 3D and several device
drivers remain in bring-up, and the OS remains under active development.

Third-party source trees and assets are acknowledged in
[Third-party notices](THIRD_PARTY_NOTICES.md), including Tabler, Lucide, Inter,
Noto Sans, the Zen cursor artwork, the vendored rust-glass toolkit and the
official VLC icon. rust-glass is MIT/Apache-2.0 (its `purple-glass` adapter is
MPL-2.0); Aegis3D's source provenance and license review is in
[docs/AEGIS3D_PROVENANCE.md](docs/AEGIS3D_PROVENANCE.md). PurpleOS code,
desktop design, shell icon masks, and generated app artwork are project-authored
except where a notice identifies otherwise.

---

## 5. Dedicated Storage Hierarchy & VFS Namespace

Storage devices in Aegis64 are decoupled from generic `/dev` character devices and categorized into dedicated, type-safe hardware paths:

| Storage Mount Path | Hardware Category | Supported Controllers & Protocols |
| :--- | :--- | :--- |
| `/hdd/hdd1`, ... | Hard disks | Legacy ATA PIO (LBA28) and SATA AHCI (LBA48) |
| `/ssd/ssd1`, ... | Solid-state storage | SATA AHCI and the first active namespace on each NVMe controller |
| `/usb`, `/sdxc`, `/sdhc` | Removable storage | USB mass storage and SD block I/O are unavailable |
| `/dev` | Non-Storage Devices | Character & pseudo devices (`null`, `zero`, `console`) |
| `/proc` | Introspection | Virtual procfs (`version`, `meminfo`, `uptime`, `cpuinfo`, `tasks`) |
| `/tmp` | Volatile Storage | In-memory TmpFS with a 4 KiB per-file limit |
| `/` | Root Storage | Mounted AegisFS volume (v2/v3/v4) from GPT partition |

AHCI and NVMe support logical blocks of 512 to 4096 bytes. GPT and the AegisFS boot path currently require 512-byte logical blocks. Storage paths expose read-only sector-zero inspection. Writes to raw device paths are rejected to protect partition metadata; persistent file writes are available only through the mounted filesystem.

---

## 6. Interactive Console: AegisShell 2.5 (MS-DOS & Linux POSIX Hybrid)

AegisShell 2.5 provides a complete terminal environment combining the ergonomics of **MS-DOS**, the utility of **Base Linux CLI**, and **Natural Expressive English Phrasing**:

### Command Matrix

| MS-DOS Command | Linux POSIX Command | Natural English Syntax | Description |
| :--- | :--- | :--- | :--- |
| `cd <path>` / `chdir` | `cd <path>` | `go to <path>` | Changes current working directory (`cd /proc`, `cd /ssd`, `cd ..`) |
| `cd` | `pwd` | `show current folder` | Displays current working directory |
| `dir [path]` | `ls [-l] [path]` | `show files [in path]` | Lists directory entries with file size, directory flag, and dates |
| `tree` | `tree` | `show tree` | Visual ASCII hierarchy of root, virtual mounts, and storage nodes |
| `type <file>` | `cat <file>` | `read <file>` / `peek` | Reads and outputs file contents via unified VFS |
| — | `head [-n lines] <file>`| `show first lines` | Displays the first N lines of a file (default 10) |
| — | `tail [-n lines] <file>`| `show last lines` | Displays the last N lines of a file (default 10) |
| `copy <src> <dst>` | `cp <src> <dst>` | `copy <src> to <dst>` | Copies files across filesystems (AegisFS, TmpFS, ProcFS) |
| `ren` / `move` | `mv <src> <dst>` | `move <src> to <dst>` | Moves or renames files |
| `del <file>` / `erase` | `rm <file>` | `delete <file>` | Deletes a file from storage |
| — | `touch <file>` | `create <file>` | Creates an empty file |
| — | `echo <text> > <file>` | `write [to] <file> <text>` | Overwrites file with specified text content |
| — | `echo <text> >> <file>`| `append [to] <file> <text>`| Appends text content to file |
| `md <dir>` / `mkdir` | `mkdir <dir>` | `create folder <dir>` | Creates a new directory |
| `rd <dir>` / `rmdir` | `rmdir <dir>` | `delete folder <dir>` | Removes a directory |
| `find <str> <file>` | `grep <pattern> <file>` | `search <str> in <file>` | Filters and outputs matching lines in text file |
| — | `wc <file>` | `count lines in <file>` | Counts lines, words, and byte size of a file |
| `debug / dump` | `hexdump` / `xxd` / `hex` | `dump <file\|device>` | 16-byte hex + ASCII memory dump of files or storage nodes |
| `ver` | `uname -a` | `show version` | Displays kernel version, edition, and compiler architecture |
| `date` / `time` | `date` | `show time` / `show date` | Reads real CMOS Real-Time Clock (RTC) chip timestamp |
| `mem` | `free` | `show memory` | Displays total, used, and free physical memory and frame counts |
| — | `whoami` / `id` | `show user` | Displays current security context (`root` Ring 0 Supervisor) |
| — | `ps` / `tasks` | `show tasks` | Lists active threads, scheduling states, and CPU affinities |
| `cls` | `clear` | `clear screen` | Clears video framebuffer and serial console |
| `mount` | `mount` | `show mounts` | Lists active VFS mountpoints and backing block devices |
| — | `sync` | `sync storage` | Flushes dirty block buffers and commits journal transactions |
| — | `remount <ro\|rw>` | `remount volume as` | Toggles volume between Read-Only and Read-Write mode |
| — | `ifconfig` / `ip` | `show network` | Displays Ethernet interfaces, IP addresses, and MAC addresses |
| — | `arp` | `show arp` | Displays kernel dynamic ARP table entries |
| — | `ping <ip>` | `ping to <ip>` | Transmits ICMP Echo packets through pure Rust network stack |
| — | `posix [status\|test]` | `show posix` | Displays POSIX subsystem status & runs 8-test validation suite |
| — | `memdiag` | — | Displays heap pressure, peak allocation, fragmentation, and PMM stats |
| — | `kevents` | — | Displays live kernel event ring (`SEC_AUDIT`, `FS_WRITE`, `FS_DELETE`, etc.) |
| — | `secaudit` | — | Displays security audit event ring (`CAP_DROP`, `CAP_DENIED`) |
| — | `syshealth` | — | Displays boot phase timing, active tasks, network/security health report |
| — | `ipcstat` | — | Displays active IPC channels, queued messages, and active POSIX pipes |
| — | `reboot` / `restart` | `restart system` | Reboots machine via 8042 keyboard controller |

---

## 7. Native POSIX Subsystem (IEEE Std 1003.1-2024 / Linux x86_64 ABI)

Aegis64 contains a Rust POSIX compatibility layer for future applications. The kernel is written in Rust, while required CPU, device, and ABI constants remain part of the implementation. The project is under active development; security and conformance must be assessed feature by feature:

- **Hardware Syscall Vector:** Standard x86_64 Linux ABI (`SYSCALL`/`SYSRET` with syscall ID in `RAX`, arguments in `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`).
- **Standard Syscalls Supported:**
  - File I/O: `open` (2), `close` (3), `read` (0), `write` (1), `readv` (19), `writev` (20), `lseek` (8), `stat` (4), `fstat` (5), `openat` (257), `newfstatat` (262), `faccessat` (269), `statx` (332), `fsync`/`fdatasync` (74/75), `pipe` (22), `dup` (32), `dup2` (33).
  - Process Control: `wait4` (61), `kill` (62), `getpid` (39), `gettid` (186), `getppid` (110), `getuid` (102), `getgid` (104), `sched_setaffinity`/`sched_getaffinity` (203/204). `fork` (57) deep-clones the address space and resumes the child at the post-syscall RIP with RAX = 0; `execve` (59) loads ABI v1 APEX images into the current task (argv/envp are currently ignored; the capability mask is dropped).
  - Sockets & Events: `socket`/`bind`/`listen`/`accept`/`connect` (41–52), `sendto`/`recvfrom`, `sendmsg`/`recvmsg` (with `SCM_RIGHTS` fd passing over loopback), `shutdown`, `setsockopt`/`getsockopt` (54/55); `epoll_create1`/`epoll_ctl`/`epoll_wait` (291/233/232, level- and edge-triggered), `eventfd2` (290), `timerfd_*` (283/286/287), `ppoll` (271), `pselect6` (270).
  - Virtual Memory: `brk` (12), `mmap` (9), `munmap` (11).
  - Time & Clock: `clock_gettime` (228), `nanosleep` (35) with astronomical Gregorian leap-year CMOS RTC epoch calculation; `CLOCK_MONOTONIC` is TSC-interpolated (1 ns resolution).
  - Directories & Path: `getcwd` (79), `chdir` (80), `mkdir` (83), `rmdir` (84), `unlink` (87).
- **Per-Task File Descriptor Table:** 32 slots per task, initialized with standard console streams:
  - FD 0: `stdin` (keyboard/serial)
  - FD 1: `stdout` (serial/video framebuffer)
  - FD 2: `stderr` (serial/video framebuffer)
  - FD 3..31: Dynamically mapped to VFS file descriptors and anonymous IPC pipes.
- **Signal Handling:** POSIX.1-1990 signals 1..31 (`SIGHUP`, `SIGINT`, `SIGKILL`, `SIGTERM`, `SIGCHLD`, etc.) with atomic signal masks and pending vectors.
- **In-Kernel Verification:** Run `posix test` in AegisShell to validate all 8 core subsystems in real time, and use `src/kernel/stress.rs` for PMM, heap, DMA, atomic/spinlock, timer monotonicity, and malformed network-parser stress checks.

---

## 8. License

This project is licensed under the Aegis64/PurpleOS License (APPL) v3.0 - see the [LICENSE.md](LICENSE.md) file for details.
Third-party assets retain their own licenses; see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
