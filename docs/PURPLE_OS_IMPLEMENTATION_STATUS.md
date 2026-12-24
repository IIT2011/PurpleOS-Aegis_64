# Purple OS / Aegis64 — Kernel Implementation Status

> **Current as of 2026-12-16:** see `STATUS.md` (Dec 12–16 entries),
> `docs/SYSTEM_OVERVIEW.md` §11 (known limitations), and
> `docs/SECURITY_MODEL.md`. Corrections to §1 below: compiled-in
> `src/drivers/e1000.rs` is **deleted** (genuine APDRV module in
> `drivers-modules/e1000/`; signed QEMU RX/TX proof pending); TCP now
> has stream sessions and a TLS 1.3 client (`docs/NETWORKING_AND_TLS.md`);
> `fork`/`execve` are **real** (deep-clone fork, APEX execve with
> ABI v1 native startup record only; ABI v2 is retired and argv/envp
> are ignored — §F below is superseded by
> `docs/POSIX_CONFORMANCE_MATRIX.md`); ZYRIX kernel has landed
> (`src/zyrix/`, `docs/ZYRIX_FORMATS.md`).

See [current verification status](../STATUS.md) for the native Firefox application, multi-app signing pipeline, and the futex/socket/task-reclamation fixes. The [December 9 update](../STATUS.md#december-9-2026-update) covers disk-backed UEFI boot, PCI discovery, APDRV provenance, and TmpFS copy behavior. The [December 8 update](../STATUS.md#december-8-2026-update) covers graphics and native applications.

## Repository & Subsystem State
- Repository: `IIT2011/PurpleOS-Aegis_64`
- Branch: `Aegis_Purple`
- Architecture: `x86_64-unknown-none` (`#![no_std]`, `#![no_main]`)
- Verification Status: Kernel build, xHCI USB HID keyboard (`usb-kbd`), IntelliMouse scroll wheel, native topbar without Finder/global menus, redesigned `Purple Files` with system-file guards, ported `purple-settings`, `scripts/test_gui_keyboard.py` (3/3), and `scripts/test_ring3_isolation.py` (17/17) verified on 2026-12-06. Older standalone scripts in Section 3 describe the previous boot path. Current guest tests require a packaged UEFI disk.

---

## 1. Bridged Architectural Capabilities

### A. Pure Rust TCP/IP Network Protocol Stack (`src/net/`)
- **Ethernet II (`src/net/eth.rs`):** Framing, MAC header encapsulation, EtherType multiplexing (`0x0800` IPv4, `0x0806` ARP).
- **ARP (`src/net/arp.rs`):** Dynamic ARP cache, automated ARP request generation, and ARP reply transmission.
- **IPv4 (`src/net/ipv4.rs`):** Header parsing, checksum generation, routing, and protocol demuxing.
- **ICMP (`src/net/icmp.rs`):** Automated Echo Reply generation and client `ping` with round-trip measurement.
- **UDP (`src/net/udp.rs`) & TCP (`src/net/tcp.rs`):** Transport layer packet parsing and framing.
- **NIC Hardware DMA Integration:** Intel e1000 now lives in the genuine APDRV module `drivers-modules/e1000/` (compiled-in `src/drivers/e1000.rs` deleted; coherent DMA rings in module). RTL8139 compiled-in fallback retained in `src/drivers/rtl8139.rs`.

### B. Dedicated Storage Hierarchy & Virtual File System (VFS) (`src/fs/vfs.rs` & `src/drivers/block_dev.rs`)
- **Root Filesystem (`/`):** Backed by AegisFS (unified v2/v3/v4 driver) persistent journaled storage.
- **ATA PIO, AHCI SATA, and NVMe:** Detected ATA PIO devices (`ata_pio.rs`), polled AHCI SATA ports (`ahci.rs`), and polled NVMe controllers (`nvme.rs`) are registered under `/hdd/hddN` and `/ssd/ssdN`.
- **USB MSC and SD:** Not implemented; their block I/O remains unavailable.
- **Raw storage paths:** Sector-zero reads are available for inspection; writes are rejected to protect disk metadata.
- **Character Device Filesystem (`/dev`):** Nodes for `null`, `zero`, and `console` (strictly non-storage devices).
- **Process Information Filesystem (`/proc`):** Live kernel telemetry nodes (`version`, `meminfo`, `uptime`, `cpuinfo`, `tasks`).
- **Temporary Filesystem (`/tmp`):** Volatile RAM storage with a 4 KiB per-file limit. Oversized copies fail without modifying the destination.

### C. Per-Process Virtual Memory Isolation (`src/kernel/task.rs` & `src/mm/vmm.rs`)
- Each task structure features a dedicated `cr3: u64` field.
- `spawn_user_task()` creates an isolated 4-level PML4 page table frame via `create_pml4()`.
- Higher-half kernel space (`0xFFFF_8000_0000_0000..`) and identity mappings are mirrored into task PML4 tables.
- Hardware `switch_context` dynamically updates `%cr3` to the target task's address space.
- `reclaim_task_at()` destroys a task PML4 only after confirming no other live task shares the same `cr3`, so a thread exiting does not free page tables still used by its siblings.

### D. Inter-Process Communication (IPC) (`src/kernel/ipc.rs`)
- Thread-safe 4096-byte ring-buffered UNIX-style Pipes (`Pipe`).
- Atomic message channels for task-to-task synchronization.

### E. Native Filesystem Operations (`src/fs/aegisfs_v4.rs`)
- `copy_file(src, dst)`: Reads source bytes, allocates data blocks, and persists destination file.
- `move_file(src, dst)`: Renames dirents within directory tables.
- `delete_file(file)`: Clears dirents, frees allocated data blocks in bitmap, and zeros inode.

### F. Pure Rust POSIX 2024 / IEEE Std 1003.1 Subsystem (`src/kernel/posix.rs` & `src/kernel/syscall.rs`)
- **Syscall Calling Convention:** Linux x86_64 ABI MSR-based `SYSCALL`/`SYSRET` (`RAX`=vector, `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`).
- **Standard Syscalls:** `open`, `close`, `read`, `write`, `lseek`, `stat`, `fstat`, `pipe`, `dup`, `dup2`, `wait4`, `kill`, `mmap`, `munmap`, `brk`, `clock_gettime`, `nanosleep`, `getcwd`, `chdir`, `mkdir`, `rmdir`, `unlink`, `getpid`, `getppid`, `getuid`, `getgid`.
- **Process creation:** ~~`fork`/`execve` return `ENOSYS`~~ — **superseded 2026-12-12:** both are real (deep-clone fork; APEX execve with the ABI v1 native startup record only). See `docs/POSIX_CONFORMANCE_MATRIX.md` + `docs/AEGIS64_USERSPACE_ABI.md`.
- **Futex:** `SYS_FUTEX (202)` waiters are scoped by the caller `CR3`; `FUTEX_WAKE` only wakes waiters in the same address space and an unwoken wait returns `-ETIMEDOUT`. The futex word is re-checked under the waiter-table lock before sleeping.
- **Per-Task File Descriptor Table:** 32 descriptors per task (0=stdin, 1=stdout, 2=stderr, 3..31=VFS/pipes).
- **Dynamic RTC Epoch:** Dynamic astronomical leap-year Gregorian calendar to Unix epoch seconds calculation from CMOS hardware RTC.
- **Signals:** 32 POSIX signals supported (`SIGHUP`..`SIGSTOP`) with pending vectors, masks, and handler addresses.
- **Implementation Language:** Rust `no_std`; required platform and ABI constants are defined in code. Security and conformance claims require feature-specific verification.

### G. Advanced Kernel Subsystems
- **Topology-Aware Scheduling (`src/kernel/topology_sched.rs`):** Discovers hybrid P-core/E-core types (`CPUID.1AH`) and SMT/Core/LLC hierarchy (`CPUID.0BH`), distributing user tasks across online cores via `select_best_cpu()` with live `sched-ext` policy switching (`Balanced`, `GamingLowLatency`, `ThroughputBatch`, `PowerSave`).
- **Asynchronous Zero-Copy I/O (`src/kernel/io_ring.rs`):** `io_uring`-style SQ/CQ ring (`IoRing`, `IoSqe`, `IoCqe`) over pinned registered DMA buffers. It is an in-kernel primitive exercised by the native test suite; there is no userspace submission syscall, so it is not a live userspace interface.
- **Sandboxed eBPF VM (`src/kernel/ebpf.rs`):** Static DAG/register/bounds bytecode verifier (`verify()`) with kernel attach hooks.
- **Lockless RCU (`src/sync/rcu.rs`):** `rcu_read_lock`, `rcu_read_unlock`, `synchronize_rcu`, `RcuGuard`, and `RcuPtr<T>` with quiescent state tracking in `schedule()`.
- **Memory Intelligence (`src/mm/pmm.rs`, `src/mm/zram.rs`, `src/mm/numa.rs`, `src/mm/vmm.rs`):** Up to **192 GiB** physical RAM (`0x30_0000_0000`) via dynamically sized dual bitmaps placed below 4 GiB (0 bytes `.bss` bloat), automatic >4 GiB identity-map extension (1 GiB huge pages when `PDPE1GB` is supported, 2 MiB fallback), `< 4 GiB` DMA allocation helper (`alloc_frames_below`), lazy heap-backed RLE `zram` compression, ACPI `SRAT` NUMA discovery, and 2 MiB huge-page mapping (`map_huge_page_2m`).
- **VirtIO-GPU, Resolution & Boot Splash (`src/drivers/virtio_gpu.rs`, `src/drivers/boot_splash.rs`, `src/compositor/mod.rs`, `src/compositor/desktop.rs`):** Dynamic `resize_scanout()`, `paint_test_pattern()` removed, direct BGRT + Purple OS boot splash presentation via `present_linear_fb()`, preserved `native_width`/`native_height` so `compositor::init()` picks the larger of VirtIO-GPU's reported mode and OVMF's GOP mode (avoiding GTK's `640x480` initial placeholder), and `ui_scale_pct(height)` dynamic scaling for dock/icon sizes.
- **Glassy Engine Toggle & Performance (`src/kernel/preferences.rs`, `src/kernel/desktop_lock.rs`, `src/ui/{lock,bar,glass}.rs`, `src/compositor/blend.rs`):** Persistent `desktop.glassy` preference (`"1"`/`"0"`), first-run post-PIN `AuthMode::GlassySetup` prompt (`Enable (1)` / `Disable (2)`), rounded Euclidean drop shadows in Glassy ON mode, and full Glassy OFF fast paths (`flat_rounded_rect`, `render_flat` top bar with `shell_icon` Wi-Fi/Settings + volume glyph, skipping `render_drop_shadow`/`frost_backdrop`/stars/dock reflection) cutting full-scene desktop repaints from `~36.0 ms` to **`~1.59 ms`** (~629 FPS CPU headroom in QEMU). `RESIZE_GRAB` raised to `10` px.
- **APDRV Hardware-Matched Bundle Loading (`src/kernel/apdrv.rs`):** Runs `driver_model::init()` before bundle discovery and filters `.apdrvb` members against discovered PCI devices (ABI v3 `.rodata` match tables and legacy `packed_vendor_device`) before `load_binary()`, preserving non-PCI/virtual/filesystem members and standalone `insmod`.
- **SMP, App & Voidgate Networking Stability (`src/arch/x86_64/idt.rs`, `src/kernel/app_runtime.rs`, `src/net/{mod,dhcp,dns,sntp,socket}.rs`):** Sends timer/resched `EOI` before `handler(frame)` so context switches never leave the LAPIC ISR bit stuck, reads `posix_geteuid()` before `task::SCHED.lock()` in `monitor_snapshot()` to eliminate the System Monitor self-deadlock, and sets `ctx.family = 4` consistently on all IPv4 Voidgate hooks so conntrack no longer drops inbound TCP `SYN-ACK` packets.
- **SDK DevOS Sync (`sdk/aegis-sdk/devos/`):** Fully synced with `src/`, `boot/uefi/main.rs`, and build/signing scripts (including `rust-glass`/`purple-glass`, `zyrix-kernel`, and `iommu-enforce`), keeping all `#[cfg(feature = "dev-os")]` limitations intact.
- **Virtualization & IOMMU (`src/kernel/hypervisor.rs`, `src/drivers/iommu.rs`):** Intel VMX / AMD SVM capability probing and ACPI `DMAR` VT-d domain isolation.
- **Containers & Live Patching (`src/kernel/containers.rs`, `src/kernel/livepatch.rs`):** Per-task `cgroup` memory/task limits (`charge_memory` in `posix_mmap`) are live. Live-patching primitives (`apply_patch`/`rollback_patch`) and the hardware watchdog are implemented but currently have no in-tree callers; `kdump` panic snapshots are wired into the exception path (`idt.rs`).

### H. Native GUI Applications & Purple Monitor (applications repo: `applications/purple-monitor/`)
- **Firefox (`purple.gecko`, applications repo `applications/firefox/`):** the former Pure-Rust browser was purged 2026-12-13; the Gecko port is canonical there. Historically: Pure-Rust browser (`firefox` crate `v0.2.0`) with a Proton-style tabbed UI, `about:` pages, bookmarks/history/downloads/preferences, built-in themes, a WebExtensions runtime, `selectors`/`cssparser` CSS cascade, a step-budgeted JS engine with DOM bindings, HTTP/1.1 + HTTP/2 (HPACK) / HTTP/3 framing, cookie/cache/HSTS services, and TLS 1.3. Packaged as `purple.gecko.apapplication`.
- **Purple Monitor (`purple.monitor`):** Signed `.apapplication` with Live Aero frosted glass, CSD headerbar, dynamic refresh-rate animation pacing, radial CPU/RAM/Heap gauges, 60-sample scrolling area sparklines, per-core P/E load bars, process filtering/sorting/control (`0x1118`–`0x111b`), and live scheduler policy switching.
- **Desktop & Power Optimization:** `DockItem::Monitor` launches/focuses `purple.monitor` directly without duplicating Dock icons, the Quick Settings Monitor tile was removed, `src/main.rs` promotes AegisFS to read-write after `aegis_detect` passes, and `AegisShell::run()` uses `task::sleep(1)` when idle so Core 0 enters `hlt()`.

---

## 2. AegisShell 2.5: MS-DOS & Base Linux POSIX Hybrid Engine (`src/kernel/shell.rs`)

The interactive shell provides a unified console combining MS-DOS commands, Linux POSIX tools, and Natural English phrasing:
- **MS-DOS Ergonomics:** `dir`, `cd`, `type`, `copy`, `ren`, `del`, `md`, `rd`, `tree`, `cls`, `ver`, `date`, `time`, `mem`.
- **Linux POSIX Tools:** `ls [-l]`, `pwd`, `cat`, `head [-n]`, `tail [-n]`, `cp`, `mv`, `rm`, `touch`, `mkdir`, `rmdir`, `stat`, `grep`, `wc`, `dump/hexdump/xxd`, `free`, `ps`, `df`, `whoami`, `echo [> | >>]`.
- **Natural English Phrasing:** `copy <src> to <dst>`, `move <src> to <dst>`, `delete <file>`, `read <file>`, `show <cat>`, `ping to <ip>`, `remount volume as <mode>`.

---

## 3. Previously Reported Test Results (Not Reverified)

The results in this table are preserved from the previous report and are not evidence of the current checkout passing. No test suite was run during the current review.

| Suite | Name | Previously Reported Result |
| :--- | :--- | :--- |
| 1 | `test_qemu_shell.py` | **PASSED** (9/9) |
| 2 | `test_qemu_smp.py` | **PASSED** (10/10) |
| 3 | `test_qemu_storage.py` | **PASSED** (42/42) |
| 4 | `test_qemu_writable_storage.py` | **PASSED** (10/10) |
| 5 | `test_qemu_persistence.py` | **PASSED** (10/10) |
| 6 | `test_qemu_ahci_nvme.py` | **PASSED** (17/17) |
| 7 | `test_qemu_graphics.py` | **PASSED** (8/8) |
| 8 | `test_qemu_scheduler.py` | **PASSED** (9/9) |
| 9 | `verify_gpt_300m_layout.py` | **PASSED** (7/7) |
| 10 | `verify_qemu_keyboard_guest.py` | **PASSED** (4/4) |
| 11 | `test_qemu_posix.py` | **PASSED** (15/15) |
