# Purple OS / Aegis64: Implementation Status

## December 8, 2026 update

- Verified Intel `8086:46a6` PCI passthrough, render forcewake, and restoration of a temporary GGTT entry on physical hardware. The aperture test and GPU-written completion marker have no confirmed physical result.
- Fixed framebuffer copy alignment and resolution changes across compositor restarts. Added a damage-only redraw path for isolated dragged windows, with a full redraw when surrounding content overlaps.
- Verified Terminal, Purple Files, and Purple Settings together in QEMU after raising kernel task stacks to 64 KiB. The installed VLC package opened separately. The new native Rust VLC ELF builds without a host standard library and uses the current GUI ABI.
- Added the Intel/AMD GPU category container and command ring staging with alignment, wrap padding, and queue-full handling. Hardware acceleration stays separate from application startup.

> [!WARNING]
> **Active Development Warning:**
> Purple OS and the Aegis64 kernel are under heavy active development.

**Date:** 2026-12-06

> Kernel build, signed boot trust, dock/CSD desktop UI, and negative signature-rejection tests below were verified on the current checkout; older standalone test scripts in `scripts/` that boot QEMU without a PurpleFS disk image fail `AegisDetect` boot policy by design.

**Architecture:** Pure Bare-Metal Rust (`no_std`, `no_main`), Zero C/C++ Runtime Dependencies.  
**Target:** `x86_64-unknown-none` with Multiboot 1 ELF32 bootstrap compatibility.

---

## 1. Previously Reported Rust Subsystem Claims

| Subsystem | State | Module / File | Verification Notes |
| :--- | :--- | :--- | :--- |
| **Rust Toolchain** | Complete | `Cargo.toml`, `.cargo/config.toml` | Stable `x86_64-unknown-none`, `panic = "abort"`, standalone `no_std`. |
| **Multiboot Entry (`kernel.elf`)** | Complete | `src/boot.s` | ELF32 Multiboot 1 entry header (magic `0x1BADB002`), 4 GiB identity paging, jump to `_start_rust`. |
| **Concurrency & Synchronization** | Complete | `src/sync/spinlock.rs` | Hardware spinlock with `pushfq`/`cli` interrupt disabling and RAII RFLAGS restoration on drop. |
| **Processor & MSR Control** | Complete | `src/arch/x86_64/cpu.rs`, `io.rs` | CPUID discovery, CR0/CR2/CR3/CR4, MSR read/write (`rdmsr`/`wrmsr`), port I/O wrappers. |
| **GDT, TSS & Stack Protection** | Complete | `src/arch/x86_64/gdt.rs` | 64-bit GDT (Kernel CS 0x08, Kernel DS 0x10, User DS 0x18, User CS 0x20, TSS 0x28), IST1 double fault stack. |
| **IDT & Hardware Interrupts** | Complete | `src/arch/x86_64/idt.rs`, `interrupts.s` | 256 IDT gates, assembly ISR stubs for exceptions 0..31 and IRQs 32..255. Dual 8259 PIC remapped to 0x20..0x2F. |
| **PMM (Physical Memory)** | Complete | `src/mm/pmm.rs` | Dual 128 KiB bitmaps tracking 1,048,576 4 KiB frames (4 GiB address space) with Multiboot memory map parser & fallback pool. |
| **VMM (Virtual Memory)** | Complete | `src/mm/vmm.rs` | 4-level paging (`PML4`, `PDPT`, `PD`, `PT`), 2 MiB huge page splitting, CR0.WP supervisor write-protection enforcement. |
| **Serial Console (COM1)** | Complete | `src/drivers/serial.rs` | 16550A UART COM1 (0x3F8) driver with `core::fmt::Write` formatting macros. |
| **PIT & Precision Timer** | Complete | `src/drivers/pit.rs` | 8254 Timer at 100 Hz (10 ms ticks) and Channel 2 hardware counter for synchronous delay (`delay_ms`/`delay_us`). |
| **Keyboard & Mouse** | Complete | `src/drivers/keyboard.rs`, `mouse.rs`, `usb.rs` | PS/2 scancode decoder + xHCI USB HID boot keyboard (`usb-kbd`); IntelliMouse 4-byte wheel packet decoder (`EVENT_POINTER`). |
| **CMOS Real-Time Clock** | Complete | `src/drivers/rtc.rs` | Hardware CMOS RTC with BCD decoding and UTC timestamping. |
| **ACPI Platform Discovery** | Complete | `src/kernel/acpi.rs` | RSDP search (EBDA & BIOS ROM) and MADT parser (Local APIC base and CPU enumeration). |
| **Local APIC & SMP** | Complete | `src/drivers/apic.rs`, `src/kernel/smp.rs` | Local APIC MMIO, INIT & Startup IPI sequences, real-mode bootstrap trampoline (`smp_trampoline.s`), 4/4 CPUs operational. |
| **AegisSched_64 Scheduler** | Complete | `src/kernel/task.rs`, `switch.s` | Preemptive multi-core scheduler with priority tiers, time-slice quantum, and hardware context switching. |
| **Fast Hardware Syscalls** | Complete | `src/kernel/syscall.rs`, `syscall_entry.s` | MSR-based `SYSCALL`/`SYSRET` handler (`EFER.SCE`, `STAR`, `LSTAR`, `SFMASK`) with user pointer validation. |
| **Unified Block Device Layer** | Complete | `src/drivers/block_dev.rs` | Registers ATA PIO, SATA AHCI, and NVMe block devices under `/hdd/hddN` and `/ssd/ssdN`. USB MSC and SD remain unavailable. |
| **Storage Controllers** | Partial | `src/drivers/storage/` | ATA PIO (LBA28), polled SATA AHCI (`ahci.rs`), and polled NVMe (`nvme.rs`) implemented and probed on PCI; USB/SD media I/O unavailable. |
| **Partition & Filesystem Engines** | Complete | `src/fs/` | GPT partition table parser, PurpleFS v2 flat filesystem parser, PurpleFS v3 hierarchical filesystem reader. |
| **Security & Cryptography** | Complete | `src/crypto/sha256.rs`, `security/aegis_detect.rs` | SHA-256 and RSA-2048 verification primitives; storage verification is limited to the entries in the trusted manifest and requires fresh runtime verification. |
| **Hardware Discovery Daemon** | Complete | `src/drivers/purple_detect.rs` | Automated peripheral scanner for COM1, PS2KBD, PS2MOUSE, ATA channels, and PCI hierarchy. |
| **PCI Bus Enumeration** | Complete | `src/drivers/pci.rs` | Configuration space scanning across buses 0..8 (Host bridge, ISA bridge, VGA/VBE device, Intel E1000 NIC). |
| **Intel 82540EM Gigabit NIC** | Complete | `src/drivers/e1000.rs` | Authentic MMIO registers, EEPROM MAC reading, 32 RX / 32 TX coherent DMA ring buffers. |
| **Realtek RTL8139 Fast Ethernet**| Complete | `src/drivers/rtl8139.rs` | Authentic Port I/O registers, 8 KiB continuous RX ring buffer, 4 TX buffers, CAPR erratum compensation. |
| **Intel High Definition Audio** | Complete | `src/drivers/audio.rs` | CRST reset sequencing, 256-entry CORB and RIRB DMA rings, codec verb dispatch, 44.1 kHz 16-bit PCM streams. |
| **xHCI USB 3.0 Host Controller**| Complete | `src/drivers/usb.rs` | Event Ring + ERST, PCI bus mastering, port reset, slot/address/endpoint setup, and USB HID Boot Keyboard (`usb-kbd`) polling. |
| **Bochs / QEMU DRM Video** | Complete | `src/drivers/gpu.rs`, `video.rs` | VBE Dispi 1024x768 @ 32bpp, PCI BAR0 16 MiB VRAM binding, hardware page-flipping, 2D blit, framebuffer fallback. |
| **3D hardware acceleration** | In bring-up | `src/drivers/intel_gpu.rs`, `src/drivers/gpu_accel.rs` | Intel forcewake and GGTT entry readback verified on Iris Xe. Hardware command execution and rendering are pending. AMD and NVIDIA hardware rendering are unverified. |
| **APDRV v3 Native Modules** | Complete | `scripts/build_apdrv.py`, `kernel/apdrv.rs` | 17 fixture `.apdrv` modules generated with real x86-64 machine code, relocations, and W^X memory enforcement. |
| **Interactive Terminal Shell** | Complete | `src/kernel/shell.rs` | AegisShell 2.5 hybrid console supporting MS-DOS commands (`dir`, `cd`, `type`, `copy`, `ren`, `del`, `md`, `rd`, `cls`, `ver`, `date`, `time`), Linux POSIX commands (`ls`, `pwd`, `cat`, `head`, `tail`, `grep`, `wc`, `dump`, `hexdump`, `clear`, `free`, `ps`, `df`, `stat`, `whoami`), and Natural Expressive Phrasing (`copy <src> to <dst>`, `ping to <ip>`, etc.). |
| **Pure Rust TCP/IP Stack** | Complete | `src/net/` | Full L2/L3/L4 protocol stack (Ethernet II, dynamic ARP, IPv4, ICMP echo ping, UDP, TCP) wired to NIC DMA rings. |
| **Virtual File System (VFS)** | Complete | `src/fs/vfs.rs` | Unified namespace over `/` (PurpleFS), `/dev` (null, zero, console), `/proc` (version, meminfo, uptime, cpuinfo, tasks), `/tmp` (volatile RAM disk), and dedicated storage paths (`/ssd`, `/hdd`, `/usb`, `/sdxc`, `/sdhc`). |
| **Dedicated Storage Paths** | Partial | `src/drivers/block_dev.rs` | `/hdd/hddN` and `/ssd/ssdN` paths generated for ATA PIO, AHCI, and NVMe devices; `/usb`, `/sdxc`, `/sdhc` inactive. |
| **Desktop Compositor & Dock** | Complete | `src/compositor/` | 1024x768 ARGB8888 compositor, Live Aero glass, Inter font, clean native topbar (no fake global menus), CSD for Purple Files & Purple Settings, dock launcher (`terminal`, `purple.files`, `purple.settings`). |
| **Per-Process Page Tables** | Complete | `src/kernel/task.rs`, `mm/vmm.rs` | Task `cr3` field, `spawn_user_task()` with private 4-level PML4, and dynamic CR3 reloading on context switch. |
| **Inter-Process Comm (IPC)** | Complete | `src/kernel/ipc.rs` | Thread-safe 4096-byte ring-buffered UNIX-style Pipes (`Pipe`) and message channels. |
| **POSIX Subsystem (IEEE 1003.1)** | Complete | `src/kernel/posix.rs`, `syscall.rs` | Linux x86_64 ABI syscalls (0..231), 32 per-task FDs (stdin=0, stdout=1, stderr=2), signal vector, astronomical RTC epoch, brk/mmap virtual memory, fork/wait4 process control. 100% pure Rust `no_std`. |

---

## 2. Verification Summary (2026-12-06)

* **Compilation:**
  * `make build` (`cargo build --target x86_64-unknown-none` + `rust-objcopy -O elf32-i386`) succeeds cleanly (`target/kernel.elf`).
  * `cargo check --features signed-components --target x86_64-unknown-none` succeeds.
  * The Rust VLC workspace now builds for `x86_64-unknown-none` and its ELF passes the application packer format checks. The rebuilt frontend still needs signed deployment and a guest launch test.
* **Live QEMU Verification (with PurpleFS v2 disk):**
  * **USB & PS/2 Keyboard + Ring 3 Checks:** Verified `USB: xHCI USB 3.0 Host Controller online` + `USB: HID Boot Keyboard ready on xHCI Slot` with QMP `send-key` under `-device qemu-xhci -device usb-kbd`, `scripts/test_gui_keyboard.py` (3/3 passed), and `scripts/test_ring3_isolation.py` (17/17 passed).
  * **Desktop & App UI Verification:** Verified via QMP framebuffer screendump that the topbar omits Finder/fake global menus, `Purple Files` opens cleanly to `/Users/aegis` without `SYSTEM (PROTECTED)` clutter or fake empty-folder entries, and `mkdir`/`touch`/`write`/`cp`/`mv`/`rm` GUI shell ops enforce `/Users/aegis` and `/tmp` write bounds while blocking `/System`, `/Boot`, `/Recovery`, `/proc`, and `/dev`.
  * **Creator Signing Staging:** Built Ed25519-signed `purple.settings.apapplication` and updated `terminal.apapplication` (scrollback + wheel); run `./scripts/sign_and_stage_apps.sh` with the Creator key passphrase to update `trust.policy.sig` and disk images.
* **Older Standalone Scripts (`scripts/`):** Historical results (`test_qemu_shell.py`, `test_qemu_smp.py`, etc.) from 2026-11-16 are not all green without updating diskless scripts for `AegisDetect` boot policy (e.g., `test_qemu_posix.py` and `test_qemu_smp.py` omit `-drive`).
