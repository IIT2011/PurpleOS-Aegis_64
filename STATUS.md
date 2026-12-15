# Purple OS / Aegis64: Implementation Status

> **Current status (2026-12-16):** PurpleFS v4 — Locked In (v3/v4 implemented incl. snapshot COW hardening for tree and legacy tables; QEMU native suite 24/25 with PurpleFS cases #1–#40 verified — see `AI_RESUME_PURPLEFS_V4.md`). Application sources separated to the sibling **Aegis_Purple-Applications** repo (this repo: OS + interfaces + packaged artifacts; see `docs/APP_REPOSITORY_SEPARATION.md`). Firefox/Gecko port canonical in the applications repo, frozen at the FreeType wall (patch 0031 applied, unverified). ZYRIX kernel landed (`src/zyrix/`, `docs/ZYRIX_FORMATS.md`); TCP streams + TLS 1.3 client landed (`docs/NETWORKING_AND_TLS.md`); APDRVB bundles are the staged driver format (data-driven discovery, specificity-ordered probing). Documentation sweep 2026-12-16: all docs updated to completed work — see Dec 16 entry below. Entries below are dated history.

## December 16, 2026 — documentation sweep (all docs matched to completed work)

- **New deep-dives:** `docs/SYSTEM_OVERVIEW.md` §12 index; `docs/SECURITY_MODEL.md` (trust roots, boot chain, accounts/PIN/sudo, app/driver/network trust, non-claims); `docs/NETWORKING_AND_TLS.md` (stack map, TCP streams, TLS 1.3 V1 fail-closed profile); `docs/ZYRIX_FORMATS.md` (ZMET/ZIDX1/ZPYDB1, `/System/Zyrix/` store layout, txn FSM, `0x111F` dispatch ops); `docs/EXPERIMENTAL_SUBSYSTEMS.md` (eBPF/io_uring/hypervisor/livepatch/containers/topology/gaming/health/updater with exact wiring status).
- **Corrected to code:** driver loading is now documented everywhere as data-driven `/System/Drivers` discovery (APDRVB bundles staged instead of standalone `.apdrv`; legacy fallback only) with specificity-ordered PCI probing — the old static-bundle-table and first-match-wins descriptions in `DRIVER_ABI.md`/`SYSTEM_OVERVIEW.md` are fixed, and the e1000 binding bug is recorded as **fixed 2026-12-14** with only the Creator-signed QEMU MAC/TX/RX proof outstanding. `APDRV_FORMAT_SPECIFICATION.md` marks the `APDRVGPU` concatenation **retired** (loader rejects it; GPU is an ordinary `GPU.apdrvb` member). ksym table documented at 24 slots incl. port-I/O.
- **Directory spec** rewritten to the actual builder output (`motd`, `System/{Kernel,CLI,Configuration,Services,Frameworks,Applications,Drivers,Resources,Network,Zyrix}`, `components.manifest` exclusions, VFS-synthesized `/Users/<acct>/A/`), with the original design kept as a labelled delta. `PURPLE_OS_IMPLEMENTATION_ROADMAP` phases 0–5/7 marked complete, phase 6 in progress. `PURPLE_OS_DRIVER_SUPPORT_MATRIX` updated (genuine e1000/RTL8139 modules, GPU bundle, pending proofs).
- **ABIs:** `AEGIS64_USERSPACE_ABI.md` GUI range corrected to `0x1100..=0x111F` (spawn/DNS/HTTPS-roots/ZYRIX dispatch added); `PURPLE_GUI_ABI.md` gained `0x111C–0x111F` semantics + the no-`ring0:`-through-GUI rule; `POSIX_CONFORMANCE_MATRIX.md` gained the 2026-12-16 update (203/202/201, real fork/execve, epoll/eventfd/timerfd/statx).
- **Trust/App docs:** `AEGISDETECT_BOOT_TRUST.md` gained manifest exclusions (user apps, ZYRIX state) + `verify_repo_index`; `APAPPLICATION_SPECIFICATION.md` status now states catalog-from-policy + implemented user install (no unsigned exceptions); `ZYRIX_IMPLEMENTATION_PLAN.md` banner marks kernel phases landed; historical design docs (desktop foundations/visual/blueprint/UI spec, PurpleFS Phase-0 + 64-bit review, architecture decisions, ARM64, VOIDGATE, driver categories, APEXEC) carry 2026-12-16 currency banners pointing at the normative doc. `README.md` ZYRIX section and this file's header no longer claim "no code yet". `TESTING.md` cases corrected to #1–#40 with driver/ZYRIX/TLS proof gaps stated.

## December 14, 2026 — user/user separation

- **Per-task identity enforcement (`docs/USER_SEPARATION.md`):** Tasks now carry their own uid/gid/home (assigned at spawn/launch, preserved across profile switches); VFS home-namespace checks, POSIX writable-path checks, and mode-bit evaluation all derive identity from the calling task instead of the globally active profile. Cross-user home access is denied for open/stat/access alike; `/tmp` is sticky (owner-only delete/rename via `TmpEntry.owner_uid`); `stat` reports real inode uid/gid and `access` evaluates owner/group/other faithfully. Purple IPC channels and shared-memory regions gained owner checks, monitor task-control (kill/suspend/resume) is same-uid-or-root, `/proc/tasks` hides other users' tasks from non-root callers, every denial is recorded in the audit ring (`USER_DENIED`, see `secaudit`), and `chmod`/`fchmod` (90/91) were added. Verify in the shell with `usersep test` (10 checks, including guest Ring3 tasks spawned under distinct uids).

## December 16, 2026 update — ZYRIX kernel, TCP streams/TLS, APDRVB bundles, SDK growth

- **ZYRIX kernel implementation (`src/zyrix/`, ~9.1k lines, default-on `zyrix-kernel` feature):** pure-core identity/versioning, bounded metadata codec, constraints, resolver, index/dbgen, transaction FSM (`txn.rs`), trust outcomes; kernel adapters in `kernel.rs` (coordinator/store/dispatch). New native syscall `SYS_ZYRIX_DISPATCH (0x111f)` routed in `syscall.rs`; `app_runtime` gained the trust-coordination surface (`policy_epoch`, `trust_snapshot_view`, `classify_package`, digest-bound `verify_application` mapping) so ZYRIX never re-parses policy and AegisDetect remains the only bundle decision point. `aegis_detect::verify_repo_index` added (Creator RSA over `PurpleOS/ZYRIX-REPO/v1` domain). Shell gained read-only GUI command bridge (`gui_zyrix_command`: status/list/info/search/policy/history/verify/plan/source/repo/doctor) and sudo prompt expiry handling. Image builder seeds `/System/Zyrix/{db000000,repos,sources.dtbase}` (manifest-excluded, runtime-mutable). Design: `docs/ZYRIX_IMPLEMENTATION_PLAN.md` + `ZYRIX_PHASE0_DISCOVERY.md`.
- **Network streams + TLS:** `net/tcp.rs` gained session-based `TcpStream` API (`stream_connect/send/recv/is_eof/close`, session table); new `src/net/tls.rs` + `tls_prim.rs` + `sha512.rs` (TLS client primitives), `src/crypto/rsa.rs` extended, `https_roots.rs` touched. GUI raw-net path unchanged in contract.
- **APDRVB category bundles:** `build/drivers_apdrv/*.apdrvb` (CPU/RAM/GPU/Storage/Network/Input/USB/Audio/Filesystems/ME) generated; `mkpfs2_disk` stages bundles *instead of* individual `.apdrv` files when present (legacy fallback otherwise), plus regenerated signed `network.apdrv`/`r8139.apdrv`/`e1000.apdrv` (genuine module). Boot-time bundle expansion/loading is builder-staged; per-module `.apdrv` loading unchanged.
- **PurpleFS helpers:** `volume_generation()` and `free_inode_count()` accessors added (snapshot-event witness / capacity reporting, no format change).
- **SDK (`sdk/aegis-sdk/`):** DevOS compositor gained `debugger.rs`/`help.rs`, kernel `desktop_lock`/`dev_apps` updates; Purple Studio gui-app gained `config.rs`/`dialog.rs` (assistant/runner/screenshot/dtbase updates, AppImage dist, assets); `tools/aegis` CLI gained build/compile/cmd/doctor/new command modules. `purple.settings.apapplication`, `trust.policy(.sig)` and `cmd.dtbase` regenerated for the new build.
- **Docs/process:** new `AGENTS.md` (cmd.dtbase is sole command source of truth — no hardcoded commands), `docs/VOIDGATE_FIREWALL_DESIGN.md`, `docs/USER_SEPARATION.md`; stale `assets/references/` desktop mocks removed.

## December 15, 2026 update — dynamic APDRV drivers

- **Driver bundles no longer compiled into the kernel.** The nine `include_bytes!` APDRV embeds were removed from `src/kernel/apdrv.rs`; boot loading reads `/System/Drivers/*.apdrv` from the system volume (disk path made unconditional rather than flipping `signed-components`, whose Secure Boot handoff requirement stays off). All APDRV modules regenerated and re-signed with the Creator key (tracked copies previously failed verification: boot log showed 8 failed / 0 loaded; now 8 loaded / 0 failed).
- **Driver ABI v2** (`docs/DRIVER_ABI.md`): header `reserved` carries ABI major (low 16 bits; 0 = legacy fixtures, 2 = current) and capability requirements (DMA/PCI/MMIO/NET). Loader rejects incompatible majors and unknown capability bits. Named exports (`net_send/net_recv/net_mac/net_ready`) are resolved from the export table into a net-ops registry (`apdrv::net_ops()`), which the network stack now prefers over compiled-in NICs. Kernel service surface extended in `ksym.rs` (17 symbols: `pci_find_bar0`, `mmio_map_range`, `dma_alloc_coherent/free`, `log_str`, `memcpy/memset/memmove`).
- **Intel e1000 genuinely extracted** to `drivers-modules/e1000/` (independent Rust crate) + `scripts/build_driver_apdrv.py` (ELF-object → APDRV packager with GOT synthesis, CRC, signing). `src/drivers/e1000.rs` deleted; net dispatch (net/mod, purple_abi raw-net, desktop, shell) goes module-first, RTL8139 compiled fallback retained. Purple.gecko bundle and its trust-policy entry removed; terminal added to the signed policy (was missing, so it never entered the launcher catalog) and re-signed.
- **Sandbox missing-driver run:** with `verify_driver` temporarily stubbed (reverted), removing storage/input/gpu/network/usb modules and corrupting cpu's payload still booted to shell — all logged as failed with reasons (file-not-found / CRC mismatch), 2 loaded / 6 failed. Graceful degradation confirmed; compiled-in drivers carry the system.
- **Kernel fixes:** re-enable interrupts before parking an exited task (`exit_with_code` hlt loop ran with IF off after SYSCALL/SFMASK — intermittent whole-system freeze on GUI app close, GDB-confirmed); deferred native kill at the syscall boundary (`force_exit` + `in_syscall` guard in `schedule()`, `syscall_exit_check` epilogue) so a killed task unwinds its own locks instead of leaking them (System Monitor End Task freeze). Verified by faithful GUI repros (screendump + servo clicks): Files close→relaunch works; Monitor End Task works.
- **Known issue (documented in `docs/DRIVER_ABI.md`):** probe binding was first-match-wins — the `network.apdrv` fixture claimed the 8086:100E NIC before the genuine e1000 module was probed, so e1000 had `bound_devices == 0`. **Fix implemented 2026-12-14:** loader probes in specificity order (exact > wildcard), `network` fixture retargeted to RTL8139 (declines Intel), and `build_apdrv.py` now packages the genuine `drivers-modules/e1000` crate (previously an unwired stub fixture shadowed it). Kernel checks pass and the genuine module packages locally (unsigned); Creator-signed rebuild + QEMU MAC/TX/RX proof still pending — module RX/TX **not yet verified end-to-end**. Also (2026-12-14): RTL8139 extracted to a genuine APDRV module (`drivers-modules/rtl8139/`, new Driver ABI v2 port-I/O ksym exports; compiled-in driver retained as fallback), boot loader now distinguishes missing module files (graceful skip) from validation failures, and `unload_module` refuses bound modules. Signed QEMU proof pending for both NICs; no other driver family migrated yet (see `docs/DRIVER_ABI.md`).
- **APDRVB category bundles implemented (2026-12-14/15):** drivers now stage as signed per-category `.apdrvb` containers (Network/GPU/CPU/RAM/Storage/Input/Audio/USB/Filesystems + empty ME; 1,113-category registry in `docs/DRIVER_CATEGORIES.md`, format in `docs/APDRVB_FORMAT_SPECIFICATION.md`). Dual signatures (bundle + per-member), data-driven `/System/Drivers` discovery, GPU concatenation retired, standalone `.apdrv` retained. Sandbox QEMU-validated incl. fault injection (bad bundle/member signatures, ABI mismatch, init failure, absent drivers); sandbox also exposed and fixed two loader bugs now ported here (PCI `for_each_device` self-deadlock, frame-free aliasing on init failure). Production Creator-signed QEMU proof still pending the signing key. See `docs/DRIVER_ABI.md`.

## December 12, 2026 syscall update

- **Syscall surface completed (203 defined / 202 dispatched / 201 functional):** Wired the previously stubbed Purple native calls — `SYS_PURPLE_SHM_CREATE/MAP/UNMAP` (`0x1035..0x1037`, over the `ipc.rs` shared-memory backend with unmap + free-range allocation) and `SYS_PURPLE_TIMER_CREATE/CANCEL` (`0x1054/0x1055`, PIT-tick deadlines firing `SIGALRM` pending, swept from the scheduler tick).
- **Real `fork` (57) and `execve` (59):** Fork deep-clones the address space (`clone_pml4`) and resumes the child at the parent's post-syscall RIP/RSP with callee-saved registers preserved and RAX = 0 (entry capture in `syscall_entry.s` + `user_fork_trampoline` in `switch.s`; CR3-validated against capture races). Execve loads APEX images (ABI v1 startup record, ABI v2 Linux initial stack from real argv/envp/auxv), closes `FD_CLOEXEC` descriptors, uncharges cgroup memory, resets signal handlers/brk/VMAs, and preserves the task capability mask — exec grants no new privileges. `rt_sigreturn` (15) remains an explicit documented `-ENOSYS` until signal-delivery frames exist.
- **POSIX additions:** `readv`/`writev` (number 20 is Linux writev again; the legacy internal print call that occupied it is retired), the full socket suite (`sendto`/`recvfrom`/`sendmsg`/`recvmsg` with `SCM_RIGHTS` fd passing over loopback, `shutdown`, `setsockopt`/`getsockopt` with honored `SO_RCVTIMEO`), `openat`/`faccessat`/`newfstatat`/`statx` (nanosecond timestamps), `gettid`/`set_tid_address`, `sched_setaffinity`/`sched_getaffinity` (203/204), `fsync`/`fdatasync` (real PurpleFS sync), `epoll_create1`/`ctl`/`wait` (level- and edge-triggered, `EPOLLONESHOT`), `eventfd2`, `timerfd_create/settime/gettime`, `ppoll`, and `pselect6`. Also fixed: `poll(-1)` blocking instead of returning 0, `fstat` on sockets, socket FD leaks on task exit, and `nanosleep` undersleeping (SCHED ticks run faster than wall time; nanosleep now waits on the monotonic deadline).
- **TSC-interpolated monotonic clock:** Calibrated once at PIT init (20-tick bracket); `CLOCK_MONOTONIC`/`CLOCK_PROCESS_CPUTIME_ID` report 1 ns resolution, timerfd deadlines and poll timeouts are computed in monotonic nanoseconds, and `stat`/`statx` timestamps carry sub-second nanoseconds.
- **Verification:** The Ring3 demo (`ring3 test`) now guest-exercises fork (child register check + exit-code wait), execve of an embedded APEX guest, and eventfd/epoll-ET/timerfd/sockets/sockopt/shutdown/MSG_DONTWAIT/openat/statx/readv/SCM_RIGHTS end-to-end — all markers pass. `scripts/test_qemu_posix.py` still passes 12/12 core + 15/15 extended (its expected string was updated for fork/execve). `cargo build` and the `signed-components`/`development-sudo` feature checks pass.

## December 11, 2026 update

- **Native Firefox application (`Apps Sources/firefox/`):** The `purple-gecko-browser` demonstrator was promoted to a full Pure-Rust browser crate (`package = "firefox"`, `v0.2.0`, `MPL-2.0`). `build.sh` compiles `firefox.elf` with `-Zbuild-std` against `x86_64-aegis64` and packs it as `purple.gecko.apapplication` (`920x580`, `256 KiB` stack, embedded Inter font). New modules: `firefox_ui.rs` (Proton-style tab strip, URL bar, hover states, scrollbars, context menu, DevTools drawer built on `webrender_api` display lists), `about_pages.rs` (`about:newtab|home|addons|preferences|history|bookmarks|downloads|config|support|privatebrowsing`), `css_engine.rs` (`selectors` + `cssparser` cascade), `html_render.rs`, `js_engine.rs` (lexer/AST/scoped interpreter with step budget and DOM bindings), `extensions.rs` (WebExtensions Manifest V2/V3 runtime with content-script CSS/JS injection), `necko_h2.rs` (HTTP/2 framing + HPACK, HTTP/3/QUIC v1 framing), `necko_services.rs` (RFC 6265 cookie jar, HTTP cache, HSTS), `themes.rs` (built-in Firefox light/dark/alpenglow + Nova themes), `net_http.rs` (HTTP/1.1), and `tls13.rs` (TLS 1.3). **Superseded:** this fallback crate was purged 2026-12-13 (owner decision) and Firefox/Gecko consolidated as canonical source in the sibling applications repository (`../Aegis_Purple-Applications/applications/firefox/`, complete modified tree + port docs there). The local `gecko-src/` checkout + frozen objdir remain here untracked as build inputs (see `docs/APP_REPOSITORY_SEPARATION.md`).
- **Multi-application build/sign pipeline (`scripts/purpleos-aegis64`):** Replaced the single Purple Settings step with an `app_specs` table that builds and signs Terminal, Purple Files, purple-settings, purple-monitor, VLC, and Firefox; regenerates a unified `trust.policy` from each publisher key; signs the policy; regenerates `cmd.dtbase`; and builds all APDRV drivers. The Creator key passphrase is unlocked once (or read from `creator_key.txt`) so sub-steps no longer re-prompt.
- **Futex address-space isolation (`src/kernel/posix.rs`):** `FUTEX_WAIT` waiters now record the caller `CR3`, the value check runs under the waiter-table lock, and `FUTEX_WAKE` only wakes waiters in the same address space. A wait that is never woken returns `-ETIMEDOUT` (`-110`) instead of falsely returning success.
- **Shared-CR3 task reclamation (`src/kernel/task.rs`):** Introduced `reclaim_task_at(&mut SchedState, idx)` so task teardown no longer aliases the scheduler state. A task PML4 is destroyed only when no other live task shares its `cr3`, fixing page-table use-after-free when a thread of a multi-threaded process exits while siblings remain.
- **Socket close cleanup (`src/net/socket.rs`):** `close()` now clears the peer's back-reference (`peer_sid`) and tears down pending `accept()` children together with their peer links, preventing stale descriptor IDs from resurfacing as `closed_by_peer`.
- **Compositor overlay/cursor fix (`src/compositor/mod.rs`, `src/compositor/desktop.rs`):** The Alt-Tab strip and toast overlay now restore and redraw the cursor in a single pass so overlapping overlays no longer leave cursor artifacts. Alt-Tab window titles use styled text with clipping/bold focus weight instead of byte-slicing the title (which could panic on UTF-8 boundaries).
- **Toolchain metadata:** `aarch64-aegis64.json` now declares `os = "aegis64"` (was `"none"`), matching the x86_64 target spec. `/To be Ported Natively/` is git-ignored; it holds the external upstream Firefox/Gecko source tree used for vendored crates.

> [!NOTE]
> The out-of-tree `To be Ported Natively/firefox/` tree is required for the Firefox crate's path dependencies and is intentionally not committed. A fresh checkout without it can still build the kernel and the non-Firefox applications.

## December 9, 2026 update

- **Desktop UX, shortcuts & lock fixes:** Normalized `Ctrl+<letter>` control codes in `src/kernel/desktop_services.rs` so `Ctrl+Alt+L` lock and `Ctrl+Alt+O/N/V/F/S` shortcuts trigger reliably; added a session-only lock fallback in `src/kernel/desktop_lock.rs` when `.cred` is absent on read-only media; fixed screenshot path formatting in `src/kernel/screenshot.rs` to stay within PurpleFS v2's 55-byte path limit; fixed the top-bar clock colon (`HH:MM`), `Detail` / `PowerProfile` / `Notifications` / `Clipboard` / `PowerError` panel layouts, dynamic battery & volume indicators, and a 16-frame shutdown/restart transition animation in `src/compositor/desktop.rs` and `src/compositor/mod.rs`.
- **Clean-room drivers:** Added `src/drivers/battery.rs` (ACPI EC `0x62`/`0x66` power-source status), `probe_bcs0_ring` in `src/drivers/intel_gpu.rs` + `HARDWARE_3D_READY` wiring in `src/drivers/gpu_accel.rs` (Gen12 `BCS0` `0x22000` ring execution probe; physical `8086:46a6` hardware verification still pending), and USB Mass Storage Bulk-Only Transport / SCSI CDB primitives in `src/drivers/storage/usb.rs` (active xHCI endpoint binding still pending hardware testing).
- **Tooling & QEMU verification:** Updated `scripts/purpleos-aegis64` and `scripts/build_aegis_efi.py` with workspace creator key fallbacks (`.purpleos-keys/`, `keys/`) and single-prompt OpenSSL passphrase probing; fixed `scripts/test_qemu_posix.py` (`vars_image`, `firmware/uefi/OVMF_*.4m.fd` auto-detection, `-snapshot`, unbuffered stdout) with 12/12 POSIX checks passing; ignored `/Reference/` and `.purpleos-keys/` in `.gitignore`.
- The desktop visual pass now includes Obsidian Minimal and Aurora Amethyst
  treatments, lavender light/amethyst dark palettes, workspace chips and
  wallpaper accents, focused-window edges, optional clock/memory widget,
  cursor presets, reduced motion, a categorized app menu, and a running-app
  dock. QEMU screenshots at 1280x800 confirmed the desktop, app menu, visual
  options, light palette, and widget. On the read-only review image, changes
  correctly reported session-only; persistence across reboot on a writable
  image remains to verify. See [visual architecture](docs/DESKTOP_VISUAL_ARCHITECTURE.md).
- Desktop feature foundations now connect workspace management, preferences,
  notifications, clipboard history, dock pins, focus mode, app rules, screenshot
  capture, Purple Files operations, and signed-bundle catalog management to
  existing compositor, VFS, and GUI ABI services. The 30-item feature map and
  remaining limits are in [DESKTOP_FEATURE_FOUNDATIONS.md](docs/DESKTOP_FEATURE_FOUNDATIONS.md).
- Purple Settings and Purple Files have been expanded around those native
  services. The built Settings bundle and development filesystem image are
  regenerated in the checkout. Tabler-derived open-source icon assets and the
  official VLC icon asset/attribution are included in the source tree.
- Kernel signing/build tooling now supports a single build, sign, verify, and
  package command through `purpleos-aegis64`; the trust guide documents exact
  signature input and output. Signing keys and passphrases remain external to
  the repository.
- Implemented user-facing foundations also include per-profile preferences and
  lock configuration, CPU HWP power hints where supported, bounded TAR archive
  extraction, and larger signed application bundles. Filesystem ACL isolation
  between user homes remains unimplemented.
- AegisX64 loads the kernel exclusively from `/System/Kernel/kernel.elf` on PurpleFS and verifies `kernel.sig` before handoff. QEMU rejected a missing kernel, an invalid signature, and direct `-kernel` boot. A development image signed with a disposable test key reached the shell.
- Verified three and five vCPUs online in QEMU using 440FX and Q35 hardware profiles during PCI discovery testing. Boot and `lspci` now show PCI names and full function addresses. Unknown models fall back to a class or generic label and retain their raw IDs.
- APDRV logs show module names and source packages, including GPU members, and count loaded, skipped, and failed packages separately.
- Serial and GUI `cp` share a bounded TmpFS copy path. QEMU serial tests confirmed exact 4 KiB copies and rejection of oversized files with the destination intact.
- A separate disk missing `/System/CLI/cmd.dtbase` mounted successfully, then halted at AegisDetect before the shell could accept commands.

## December 8, 2026 update

- Verified Intel `8086:46a6` PCI passthrough, render forcewake, and restoration of a temporary GGTT entry on physical hardware. The aperture test and GPU-written completion marker have no confirmed physical result.
- Fixed framebuffer copy alignment and resolution changes across compositor restarts. Added a damage-only redraw path for isolated dragged windows, with a full redraw when surrounding content overlaps.
- Verified Terminal, Purple Files, and Purple Settings together in QEMU after raising kernel task stacks to 64 KiB. The installed VLC package opened separately. The new native Rust VLC ELF builds without a host standard library and uses the current GUI ABI.
- Added the Intel/AMD GPU category container and command ring staging with alignment, wrap padding, and queue-full handling. Hardware acceleration stays separate from application startup.

> [!WARNING]
> **Active Development Warning:**
> Purple OS and the Aegis64 kernel are under heavy active development.

**Date:** 2026-12-06

> Kernel build, signed boot trust, dock/CSD desktop UI, and negative signature-rejection tests below were verified on the current checkout. CI now packages and boots a signed UEFI disk before running the POSIX guest checks.

**Architecture:** Pure Bare-Metal Rust (`no_std`, `no_main`), Zero C/C++ Runtime Dependencies.  
**Target:** `x86_64-unknown-none` with a separate `x86_64-unknown-uefi` disk loader.

---

## 1. Previously Reported Rust Subsystem Claims

| Subsystem | State | Module / File | Verification Notes |
| :--- | :--- | :--- | :--- |
| **Rust Toolchain** | Complete | `Cargo.toml`, `.cargo/config.toml` | Stable `x86_64-unknown-none`, `panic = "abort"`, standalone `no_std`. |
| **Native UEFI Entry** | Verified in QEMU development mode | `boot/uefi/`, `src/boot.s` | AegisX64 verifies the disk ELF before transferring control to `aegis_uefi_entry`. |
| **Concurrency & Synchronization** | Complete | `src/sync/spinlock.rs` | Hardware spinlock with `pushfq`/`cli` interrupt disabling and RAII RFLAGS restoration on drop. |
| **Processor & MSR Control** | Complete | `src/arch/x86_64/cpu.rs`, `io.rs` | CPUID discovery, CR0/CR2/CR3/CR4, MSR read/write (`rdmsr`/`wrmsr`), port I/O wrappers. |
| **GDT, TSS & Stack Protection** | Complete | `src/arch/x86_64/gdt.rs` | 64-bit GDT (Kernel CS 0x08, Kernel DS 0x10, User DS 0x18, User CS 0x20, TSS 0x28), IST1 double fault stack. |
| **IDT & Hardware Interrupts** | Complete | `src/arch/x86_64/idt.rs`, `interrupts.s` | 256 IDT gates, assembly ISR stubs for exceptions 0..31 and IRQs 32..255. Dual 8259 PIC remapped to 0x20..0x2F. |
| **PMM (Physical Memory)** | Complete | `src/mm/pmm.rs` | Dual 128 KiB bitmaps tracking 1,048,576 4 KiB frames (4 GiB address space) with UEFI-translated memory map and reserved regions. |
| **VMM (Virtual Memory)** | Complete | `src/mm/vmm.rs` | 4-level paging (`PML4`, `PDPT`, `PD`, `PT`), 2 MiB huge page splitting, CR0.WP supervisor write-protection enforcement. |
| **Serial Console (COM1)** | Complete | `src/drivers/serial.rs` | 16550A UART COM1 (0x3F8) driver with `core::fmt::Write` formatting macros. |
| **PIT & Precision Timer** | Complete | `src/drivers/pit.rs` | 8254 Timer at 100 Hz (10 ms ticks) and Channel 2 hardware counter for synchronous delay (`delay_ms`/`delay_us`). |
| **Keyboard & Mouse** | Complete | `src/drivers/keyboard.rs`, `mouse.rs`, `usb.rs` | PS/2 scancode decoder + xHCI USB HID boot keyboard (`usb-kbd`); IntelliMouse 4-byte wheel packet decoder (`EVENT_POINTER`). |
| **CMOS Real-Time Clock** | Complete | `src/drivers/rtc.rs` | Hardware CMOS RTC with BCD decoding and UTC timestamping. |
| **ACPI Platform Discovery** | Complete | `src/kernel/acpi.rs` | RSDP search (EBDA & BIOS ROM) and MADT parser (Local APIC base and CPU enumeration). |
| **Local APIC & SMP** | Complete | `src/drivers/apic.rs`, `src/kernel/smp.rs` | Local APIC MMIO, INIT & Startup IPI sequences, real-mode bootstrap trampoline (`smp_trampoline.s`), QEMU boots verified with 3, 4, and 5 vCPUs. |
| **AegisSched_64 Scheduler** | Complete | `src/kernel/task.rs`, `switch.s` | Preemptive multi-core scheduler with priority tiers, time-slice quantum, and hardware context switching. |
| **Fast Hardware Syscalls** | Complete | `src/kernel/syscall.rs`, `syscall_entry.s` | MSR-based `SYSCALL`/`SYSRET` handler (`EFER.SCE`, `STAR`, `LSTAR`, `SFMASK`) with user pointer validation. |
| **Unified Block Device Layer** | Complete | `src/drivers/block_dev.rs` | Registers ATA PIO, SATA AHCI, and NVMe block devices under `/hdd/hddN` and `/ssd/ssdN`. USB MSC and SD remain unavailable. |
| **Storage Controllers** | Partial | `src/drivers/storage/` | ATA PIO (LBA28), polled SATA AHCI (`ahci.rs`), and polled NVMe (`nvme.rs`) implemented and probed on PCI; USB/SD media I/O unavailable. |
| **Partition & Filesystem Engines** | Complete | `src/fs/` | GPT partition table parser, PurpleFS v2 flat filesystem parser, PurpleFS v3 hierarchical filesystem reader. |
| **Security & Cryptography** | Complete | `src/crypto/sha256.rs`, `security/aegis_detect.rs` | SHA-256 and RSA-2048 verification primitives; storage verification is limited to the entries in the trusted manifest and requires fresh runtime verification. |
| **Hardware Discovery Daemon** | Complete | `src/drivers/purple_detect.rs` | Automated peripheral scanner for COM1, PS2KBD, PS2MOUSE, ATA channels, and PCI hierarchy. |
| **PCI Bus Enumeration** | Complete | `src/drivers/pci.rs` | Configuration-space scan across buses 0–8 with known device names and class-based fallback. |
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
| **Desktop Compositor & Dock** | Complete | `src/compositor/` | 1024x768 software compositor with blur, alpha composition, and glass effects independent of 3D queue readiness; Inter font, native topbar, CSD, and dock launcher. |
| **Per-Process Page Tables** | Complete | `src/kernel/task.rs`, `mm/vmm.rs` | Task `cr3` field, `spawn_user_task()` with private 4-level PML4, and dynamic CR3 reloading on context switch. |
| **Inter-Process Comm (IPC)** | Complete | `src/kernel/ipc.rs` | Thread-safe 4096-byte ring-buffered UNIX-style Pipes (`Pipe`) and message channels. |
| **POSIX Subsystem (IEEE 1003.1)** | Complete | `src/kernel/posix.rs`, `syscall.rs` | 98 Linux x86_64 ABI numbers (0..332, incl. readv/writev, socket suite with SCM_RIGHTS over loopback, openat family + statx, epoll/eventfd/timerfd, ppoll/pselect6), 32 per-task FDs (stdin=0, stdout=1, stderr=2), signal vector, astronomical RTC epoch, TSC-interpolated monotonic clock, brk/mmap virtual memory, and wait4. Fork (deep address-space clone) and execve (APEX images) are implemented; `rt_sigreturn` is a documented `-ENOSYS` pending signal-delivery frames. 100% pure Rust `no_std`. |

---

## December 9, 2026 Update

### Review fixes

- Moved preference disk writes out of the compositor lock and kept readers out
  of the storage-I/O critical section. A nonblocking persistence gate makes
  overlapping updates session-only instead of waiting on disk.
- Moved PIN verification outside the compositor lock.
- Power profile requests now broadcast a reschedule IPI so each online CPU
  applies the HWP hint locally.
- The software display fallback keeps blur, shadows, translucent fills, native
  glass windows, and Settings effects active without a verified GPU queue.
  Icon/image coverage is alpha blended separately so icons remain smooth.
- Clarified the RDRAND salt fallback and that profile-specific home paths do
  not provide filesystem isolation.
- Made the legacy hashed MOTD/text baseline diagnostic rather than boot-critical,
  excluded optional text and license files from newly signed component
  manifests, and made the signing script rebuild the kernel before packaging.
- CI now builds a transiently signed UEFI disk, boots it in QEMU, and runs the
  POSIX guest checks. The signing key is generated for the CI job and is not
  committed.
- Real 3D command submission and rendering remain unverified; forcewake and
  GGTT readback alone do not enable the visual effects.

These changes have not yet been run through the CI workflow or a physical GPU
queue verification.

## Previous Verification Summary (2026-12-06)

* **Compilation:**
  * `make build` builds the kernel ELF at `target/x86_64-unknown-none/debug/aegis64`. The UEFI loader and disk are built separately.
  * `cargo check --features signed-components --target x86_64-unknown-none` succeeds.
  * The Rust VLC workspace now builds for `x86_64-unknown-none` and its ELF passes the application packer format checks. The rebuilt frontend still needs signed deployment and a guest launch test.
* **Live QEMU Verification (with PurpleFS v2 disk):**
  * **USB & PS/2 Keyboard + Ring 3 Checks:** Verified `USB: xHCI USB 3.0 Host Controller online` + `USB: HID Boot Keyboard ready on xHCI Slot` with QMP `send-key` under `-device qemu-xhci -device usb-kbd`, `scripts/test_gui_keyboard.py` (3/3 passed), and `scripts/test_ring3_isolation.py` (17/17 passed).
  * **Desktop & App UI Verification:** Verified via QMP framebuffer screendump that the topbar omits Finder/fake global menus, `Purple Files` opens cleanly to `/Users/aegis` without `SYSTEM (PROTECTED)` clutter or fake empty-folder entries, and `mkdir`/`touch`/`write`/`cp`/`mv`/`rm` GUI shell ops enforce `/Users/aegis` and `/tmp` write bounds while blocking `/System`, `/Boot`, `/Recovery`, `/proc`, and `/dev`.
  * **Creator Signing Staging:** Built Ed25519-signed `purple.settings.apapplication` and updated `terminal.apapplication` (scrollback + wheel); run `./scripts/sign_and_stage_apps.sh` with the Creator key passphrase to update `trust.policy.sig` and disk images.
* **Older Standalone Scripts (`scripts/`):** Historical results are from the previous boot path. Scripts such as `test_qemu_posix.py` and `test_qemu_smp.py` still require migration to the packaged UEFI disk.

## Recent Progress Summary (2026-12-10)

* **Clean-Room 3D Acceleration (`Aegis3D`):** Implemented Q16.16 fixed-point Ring 0 3D command engine (`src/drivers/gpu3d.rs`), homogeneous 6-plane clipping, Z-buffered rasterization, Blinn-Phong/Gouraud/Flat/Textured/Toon shaders, procedural meshes, `SYS_PURPLE_GPU_SUBMIT_3D` (`0x1008`), and `gpu3d bench`/`stats`.
* **Kernel, POSIX.1-2024, VFS & Networking:** Upgraded heap to 8 MiB, added `/dev/urandom`/`random`/`full`/`kmsg`/`rtc0`, 14 `/proc/*` nodes, 16 POSIX syscalls + `FIONREAD`, RFC 2131 DHCPv4 client, active TCP & HTTP/1.1 clients, DNS cache, and expanded `cmd.dtbase` to 156 signed commands.
* **Pure-Rust VLC Media Player (`Apps Sources/VLC/`):** Ported `Playlist`, `AuDemuxer`, `AiffDemuxer`, and G.711 μ-law/A-law + PCM codecs aligned with PurpleOS syscalls (`fs.rs`), embedded official VideoLAN `32x32` XPM & `128x128` PNG cones (`logo.rs`), integrated `Inter` outline typography (`sdk/gui/inter.rs`), matched the desktop VLC layout without a duplicate in-window menu bar, and kept upstream `vlc/` unmodified and gitignored.
* **Desktop Compositor, Global Application Bar & Fluid Animations (`src/compositor/`):** Replaced top-bar workspace chips with an interactive Global Application Bar (`Panel::GlobalMenu`), removed all remaining workspace modules, hotkeys, preferences, and Purple Settings workspace rules, removed the `Recently used` section from the Applications launcher, added cubic-bezier ease-out window open/maximize/snap/minimize/restore animations, focus border pulse, Windows 7 Aero diagonal titlebar sheen, panel glide transitions, macOS dock wave lift & launch bounce, and a live twinkling starfield.
* **Verification:** Built and signed all bundles, `trust.policy`, `cmd.dtbase`, `aegis64`, `Aegisx64.efi`, `build/disk.img`, and `build/aegis64-uefi.img`; verified live QEMU rendering across desktop, VLC, Global Menu, Control Center, and Applications launcher states (screenshots saved in `screenshots/`).
* **Phase 13 Native Feature Expansion:**
  * **Memory (`src/mm/heap.rs`):** Added `MemoryPressure`, `HeapDiagnostics`, peak/alloc/free/failed counters, fragmentation/pressure diagnostics, and `memdiag` shell command.
  * **Kernel Events (`src/kernel/events.rs`, `src/fs/vfs.rs`):** Added 64-entry `KernelEvent` ring, `SYS_PURPLE_EVENT_POLL` (`0x10B0`), `SYS_PURPLE_EVENT_SUB` (`0x10B1`), VFS touch/write/delete hooks, and `kevents` shell command.
  * **Security Audit (`src/crypto/audit.rs`):** Added 32-entry `AuditEntry` ring (`CapDenied`, `CapDrop`), `SYS_PURPLE_SEC_AUDIT_READ` (`0x10B2`), and `secaudit` shell command.
  * **Loopback (`src/net/mod.rs`):** Added `lo0` (`127.0.0.1/8`) IPv4+ICMP checksummed echo path and `LOOPBACK_PACKETS` counter (`ping 127.0.0.1`).
  * **Health & Accounting (`src/kernel/health.rs`, `src/kernel/task.rs`, `src/main.rs`):** Added `BootPhase` milestone timing, `cpu_ticks`/`syscall_count` task accounting, `SystemHealthReport`, `SYS_PURPLE_HEALTH_CHECK` (`0x10B3`), and `syshealth` shell command.
  * **IPC Diagnostics (`src/kernel/ipc.rs`, `src/kernel/purple_abi.rs`):** Added `active_pipe_count()`, `PurpleIpcStats`, `SYS_PURPLE_IPC_STATS` (`0x10B4`), and `ipcstat` shell command; kept kernel `.bss` end (`0x7F2459`) under OVMF's `0x800000` boundary.
  * **QEMU Verification:** `sign_and_stage_apps.sh --build-std` passed; `verify_phase13.py` passed `16/16` native subsystem checks (`skipped: 0`), `12/12` core POSIX + `10/10` extended POSIX checks (`fork` and `execve` currently return `ENOSYS`), and live `memdiag`, `kevents`, `secaudit`, `syshealth`, `ipcstat`, and `ping 127.0.0.1` shell checks.
* **Security Remediation, System Hardening & Modern Lock Screen:**
  * **VMM, PMM & POSIX Memory Hardening (`src/mm/vmm.rs`, `src/mm/pmm.rs`, `src/kernel/posix.rs`):** Hardened `posix_mprotect()` with `checked_add`, `USER_SPACE_MIN..USER_SPACE_MAX`, W^X enforcement, VMA ownership + `(PAGE_USER | PAGE_SW_OWNED)` verification, and per-page rollback; made `posix_mmap()` and `posix_brk()` transactional; implemented VMA splitting in `posix_munmap()`; added `PAGE_SW_OWNED`, `VMM_LOCK` in `get_mapping()`, empty PT/PD/PDPT reclamation in `unmap_page()`, shared `KERNEL_PML4` PT/PD/PDPT unsharing with OOM rollback, and atomic `pmm::free_frames()` range validation.
  * **Process Lifecycle & FDs (`src/kernel/task.rs`, `src/kernel/posix.rs`, `src/kernel/syscall.rs`):** Replaced hardcoded `4`-page stack free in `posix_wait4()` with `Task::stack_pages` (`16`), fixed `dup`/`dup2` pipe refcounting, closed FDs on task exit/reap, fixed `SCHED`/`OPEN_FILE_TABLE` lock ordering, propagated `copy_to_user` errors in `posix_getdents64()`, and wired truthful `syscall_count` telemetry.
  * **PurpleFS Redo Journal & VFS Consistency (`src/fs/purplefs_v4.rs`, `src/fs/vfs.rs`):** Implemented CRC32-verified metadata redo journaling (`recover_journal()`, `commit_metadata_tx()`), rejected empty/`>55`-byte filenames, prevented orphan inodes and directory writes, synced superblock `free_blocks`, and fixed `vfs::rmdir()` to commit disk removal before clearing `VFS_DIRS`.
  * **Event Bus, Audit & Drivers (`src/kernel/events.rs`, `src/kernel/purple_abi.rs`, `src/kernel/apdrv.rs`, `src/drivers/dma.rs`):** Rejected event subscriber overflow with `-ENOSPC`, added `unsubscribe()` on task exit, gated `SYS_PURPLE_SEC_AUDIT_READ` behind `PURPLE_CAP_SYS_ADMIN` (`-EPERM`), filtered non-admin `SYS_PURPLE_EVENT_POLL`, added APDRV W^X failure rollback, and guarded `dma::alloc_coherent` with `checked_add`.
  * **Modern Purple OS Lock Screen (`src/compositor/lock_screen.rs`, `src/kernel/desktop_lock.rs`, `src/compositor/mod.rs`):** Added cosmic indigo-violet atmospheric gradient, geometric hero clock + Zeller date display, frosted glass auth card, user avatar, masked PIN pill track, interactive `Unlock` button, ease-out entrance, damped error shake, `reduce_motion` support, and idle-redraw elimination.
  * **QEMU Verification:** `sign_and_stage_apps.sh --build-std` passed; `verify_phase13.py` passed `19/19` native subsystem checks (`skipped: 0`) and `12/12` core + `15/15` extended POSIX checks (`fork` and `execve` currently return `ENOSYS`).
* **Phase 2 Security Hardening:**
  * **First-Run Auth Enrollment (`src/kernel/desktop_lock.rs`, `src/compositor/lock_screen.rs`, `src/kernel/app_runtime.rs`):** Removed predictable default PIN `1234` and `init_session_only()`, added `AuthMode` (`EnrollingNew`, `EnrollingConfirm`, `Enrolled`, `StorageRecovery`), required writable-storage PIN enrollment + confirmation before unlock, fixed post-derivation lockout timestamping, and blocked `SYS_DESKTOP_PIN_SET` while locked.
  * **PurpleFS Journal Durability (`src/fs/purplefs_v4.rs`):** Propagated all read/write/flush errors (`flush_device()`), prevented clearing committed journal records before replay + flush succeed, rejected corrupt journal CRCs/counts/targets, removed non-atomic sequential fallback, routed `set_owner`/`set_mode`/`chown_prefix`/`move_file` through `commit_metadata_tx()`, and added `run_journal_fault_tests()`.
  * **Refcounted VMM Ownership (`src/mm/vmm.rs`):** Added `PT_REFS` (`MAX_PT_REFS = 256`, `KERNEL_PINNED`), `clone_pml4()`, shared-table unmap protection, refcount-gated table reclamation, and `run_vmm_ownership_tests()`.
  * **QEMU Verification:** `sign_and_stage_apps.sh --build-std` passed; live UEFI QEMU `nativetest` passed `22/22` (`skipped: 0`, including auth, journal fault-injection, and VMM ownership tests) and `posix test` passed `12/12` core + `15/15` extended checks (`fork` and `execve` currently return `ENOSYS`).
* **Master Autonomous Engineering Expansion (Motion, Desktop, Gaming, Updater, ARM64 & Gecko Shim):**
  * **Security & `io_ring` Hardening (`src/kernel/io_ring.rs`):** Enforced `bufs[buf_idx].owner_pid == ring_owner_pid` on `ReadVfs`/`WriteVfs` DMA operations (returning `-14` / `-EFAULT` on cross-PID access).
  * **Centralized Motion Engine (`src/compositor/motion.rs`, `src/compositor/mod.rs`):** Added shared frame clock (`begin_frame_dt_ms`), adaptive `QualityTier` (`Cinematic`, `Balanced`, `Minimal`, `Gaming`) driven by measured frame times, fixed-point `EaseCurve` (`Linear`, `EaseOutCubic`, `EaseInOutCubic`, `EaseOutBack`), interruptible/reversible `Timeline`, damped `Spring`, and `reduce_motion` compliance.
  * **Desktop Shell (`src/kernel/desktop_services.rs`, `src/compositor/desktop.rs`, `src/compositor/mod.rs`, `src/compositor/client.rs`):** Added translucent notification toast overlay (`latest_toast` + `render_toast_overlay()`) with automatic Focus Mode / Gaming Mode suppression, and `Alt-Tab` switcher preview strip (`render_alt_tab_strip()`).
  * **Gaming Ecosystem (`src/kernel/gaming.rs`, `src/kernel/mod.rs`):** Added reversible `GamingMode` (switching `topology_sched::SchedPolicy::GamingLowLatency` and `motion::QualityTier::Gaming`), 4-slot controller registry with analog deadzones, and 8-slot per-game profile registry.
  * **Transactional Updater & Recovery (`src/kernel/updater.rs`, `src/kernel/mod.rs`):** Added SHA-256 verified update staging (`stage_and_verify`), `commit()`, `rollback()`, and `recovery_check()`.
  * **ARM64 Foundations (`src/arch/aarch64/mod.rs`, `src/arch/mod.rs`, `aarch64-aegis64.json`, `docs/ARM64_PORTING_ARCHITECTURE.md`):** Added non-bootable AArch64 HAL architectural groundwork (GICv2/v3, PSCI, ARMv8 4 KiB descriptors, `cntvct_el0`/`cntfrq_el0`).
  * **Firefox / Gecko Platform Shim (`sdk/purple_gecko_shim/`, `docs/FIREFOX_PORT_ARCHITECTURE.md`):** Added `#![no_std]` Rust ABI adapter crate (`GeckoWindowEvent`, `GeckoPlatformCapabilities`, `validate_wx_prot`, `raw_syscall3`) and documented Stage 3 of 19 status with MPL-2.0 boundaries. (Note 2026-12-14: `sdk/purple_gecko_shim/` and `docs/FIREFOX_PORT_ARCHITECTURE.md` were later removed from this repo during repository separation; canonical copies live in the applications repo under `applications/firefox/`.)
  * **Verification:** `cargo check` passed with 0 errors for `purple-gecko-shim`, `aegis64`, and `aegis64 --features signed-components`; built and signed `aegis64`, `Aegisx64.efi`, `build/disk.img`, and `build/aegis64-uefi.img` (`256 MiB`); live UEFI OVMF QEMU booted cleanly with `posix test` (`12/12` core + `15/15` extended), `syshealth` (`HEALTHY`), and `nativetest` (`24/25` passed, `skipped: 0`; `NATIVE TEST 6/10` network telemetry failed in headless Q35 without explicit NIC config, while `23/23`–`25/25` passed).
