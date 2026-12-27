# Aegis64 Architecture

The current desktop uses a software compositor and the native GUI ABI. Applications can start independently of hardware 3D readiness. Intel hardware bring-up lives in `src/drivers/intel_gpu.rs`, and the command ring staging logic lives in `src/drivers/gpu_ring.rs`. See [Status](STATUS.md) for verified milestones.

## 1. System Overview

Aegis64 is a monolithic, 64-bit native operating system kernel developed for x86-64 hardware.

```mermaid
graph TD
    Firmware[UEFI firmware] --> Loader[AegisX64 on the EFI System Partition]
    Loader --> Verify[Read and verify kernel.elf and kernel.sig on AegisFS]
    Verify --> Entry[aegis_uefi_entry and _start_rust]
    Entry --> Memory[Physical and virtual memory initialization]
    Memory --> Scheduler[SMP and preemptive scheduler]
    Scheduler --> Trust[Mount AegisFS and enforce AegisDetect boot policy]
    Trust --> Desktop[Software compositor and AegisShell]
```

AegisX64 reads `/System/Kernel/kernel.elf` and `/System/Kernel/kernel.sig` from
the AegisFS partition on the same GPT disk as the EFI System Partition. It
verifies the kernel signature before mapping the ELF. Aegis64 requires that
disk-backed UEFI handoff. See [boot trust](docs/AEGISDETECT_BOOT_TRUST.md) for
the signing and packaging workflow.

## 2. Core Protection Boundaries

- **Privilege Levels:**
  - Kernel core, scheduler, and memory management execute in **Ring 0**.
  - Native GUI application bundles execute in **Ring 3** with narrow syscall interfaces.
- **Memory Protection (W^X):**
  - Code sections (`.text`, `.boot`) are mapped `Read + Execute` (No Write).
  - Data, BSS, and stacks are mapped `Read + Write` with the No-Execute (`NX`) bit enforced.
  - Page table modifications trigger `invlpg` invalidation.
- **Hardware Isolation:**
  - Interrupt vectors 0..31 are dedicated to CPU exceptions with full register dumping and CR2 decoding.
  - Hardware interrupts are mapped cleanly to IRQ 32..47 via the 8259 PIC.

## 3. Virtual File System (VFS) & Storage Architecture

Aegis64 implements a hierarchical Virtual File System (`src/fs/vfs.rs`) multiplexing multiple storage drivers:
- `/` -> AegisFS (unified v2/v3/v4) journaled persistent storage on GPT block devices (ATA, AHCI SATA, NVMe PCIe).
- `/dev` -> DevFS providing character/block device interfaces (`/dev/null`, `/dev/zero`, `/dev/console`, `/dev/compositor`).
- `/proc` -> ProcFS exposing dynamic kernel state (`/proc/version`, `/proc/meminfo`, `/proc/uptime`, `/proc/cpuinfo`, `/proc/tasks`).
- `/tmp` -> Volatile TmpFS with eight file slots and a 4 KiB limit per file. Copying a larger file to this mount returns an error before changing the destination.

## 4. Pure Rust TCP/IP Network Protocol Stack

A native L2/L3/L4 protocol stack (`src/net/`) is integrated directly with hardware NIC drivers:
- **Layer 2:** Ethernet II framing (`eth.rs`) and dynamic ARP resolution cache (`arp.rs`).
- **Layer 3:** IPv4 packet framing with 16-bit Internet Checksum validation (`ipv4.rs`) and ICMP echo responder (`icmp.rs`).
- **Layer 4:** UDP datagram multiplexing (`udp.rs`) and TCP segment processing (`tcp.rs`).
- **Hardware Binding:** DMA descriptor ring interfacing with APDRV modules (`e1000`, `rtl8139`, `r8169`, `igc`, `virtio-net`, `vmware-vmxnet3`, `usb-net`), wireless facade (`src/drivers/wlan.rs` + 90 `iwlwifi`/`rtlwifi` modules), and compiled-in fallback NICs. Includes built-in VoidGate fallback (`src/net/voidgate_builtin.rs`, `src/net/firewall.rs`) alongside signed `.apsvc` service modules.

## 5. Per-Process Virtual Address Spaces

Tasks support independent 4-level PML4 page tables (`src/kernel/task.rs`):
- `cr3` field in `Task` structure holding the physical address of the task's PML4 root.
- Higher-half kernel mapping (`0xFFFF_8000_0000_0000..`) mirrored into all task page tables.
- Hardware `switch_context` reloads `%cr3` dynamically during preemptive task switches.

## 6. Expressive Shell Grammar

AegisShell 2.0 (`src/kernel/shell.rs`) features natural English command syntax (`copy <source> to <destination>`, `move <source> to <destination>`, `delete <file>`, `show <category>`, `ping to <ip>`, `remount volume as <mode>`, etc.) alongside classic command shortcuts.

## 7. PCI discovery and APDRV provenance

PCI enumeration identifies each function by bus, slot, and function. Boot and
`lspci` use the same device-name lookup, and PurpleDetect records the same vendor
and model names. The built-in name table covers selected IDs. Other devices use
their PCI class where recognized, or a generic label, with their raw IDs available
in the inventory.

APDRV logs identify the loaded module and its source package. Development kernels
read embedded APDRV packages. The `signed-components` kernel reads packages from
`/System/Drivers`. GPU category members are reported by module name. The
summary counts packages and reports hardware skips separately from load failures.

## 8. Purple Desktop compositor and preferences

The desktop is a CPU-rendered scene owned by `src/compositor/`. The kernel
compositor owns the framebuffer and window surfaces; native applications use
the GUI syscall/ABI to create windows, submit events, and present pixels. The
renderer remains available when experimental 3D acceleration is absent.

The scene pipeline in `src/compositor/pipeline.rs` restores the cached,
scaled wallpaper in damaged regions, draws optional desktop widgets below app
windows, composites visible windows in z order, draws the top bar and dock,
renders the active desktop panel, and draws the cursor. Window visibility is
filtered by a four-value `WorkspaceId` (Main, Work, Media, Tools). The top bar
shows a clickable chip for each workspace. Workspace-specific tint and star
accents are applied while rendering the wallpaper cache; Main has no extra
accent, and the selected wallpaper asset/preference remains unchanged.

The dock reflects running applications, shows running indicators, and uses
hover/lift animation unless Reduce Motion is active. The app menu groups
system/productivity and media apps and includes a recent-running-app row. The
focused window edge uses the selected accent while inactive edges are muted.
Obsidian Minimal lowers glass/reflection effects; Aurora Amethyst uses a deep
violet surface with restrained teal/pink accents. Lavender Light and Amethyst
Dark are palette treatments over the same shell and wallpaper. Cursor rendering
supports white, lavender, high-contrast, and larger variants. The optional
compact desktop widget shows workspace, time, and memory information.

Purple Settings is the global preference writer. Its GUI ABI preference calls
read and update a bounded, versioned preference store in
`src/kernel/preferences.rs`. The store loads from the active profile's
`/Users/<user>/desktop.prefs`; writes are persisted through VFS when storage is
writable and report session-only status when it is read-only. A preference
generation counter causes the compositor to refresh its scene after visual
settings change. Preference values are validated printable key/value records;
they are configuration, not a secret store or authorization boundary.

For concrete preference keys, visual behavior, keyboard controls, and known
gaps see [Desktop visual architecture](docs/DESKTOP_VISUAL_ARCHITECTURE.md)
and [Desktop feature foundations](docs/DESKTOP_FEATURE_FOUNDATIONS.md).
