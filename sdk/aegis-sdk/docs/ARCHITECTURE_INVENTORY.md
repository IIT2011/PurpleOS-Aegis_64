# Architecture inventory — what exists, what is partial, what is absent

Audit of PurpleOS-Aegis_64 (kernel) as used by this SDK. Sources:
`docs/*_SPECIFICATION.md`, `src/kernel/{apapplication,apdrv,app_runtime}.rs`,
`src/security/aegis_detect.rs`, `scripts/{package_gui_app,build_apdrv}.py`,
`sdk/gui/*`. If this file and the kernel tree disagree, the kernel wins.

## Stable / implemented

| Area | Reality |
|---|---|
| Kernel | Single-crate Rust `aegis64`, stable toolchain, `x86_64-unknown-none` (+ build-std). |
| Boot trust | UEFI Secure Boot → AegisX64 loader (Creator RSA-2048 verifies `kernel.elf`) → AegisDetect boot policy → accounts → app runtime. |
| GUI ABI v1 | Syscalls `0x1100..0x111E` (window/create/present/poll, alloc/free, glass, prefs, notify, clipboard, install/remove gated to `purple.files`, profile calls gated to `purple.settings`, monitor calls gated to `purple.monitor`, DNS `0x111D`, HTTPS roots `0x111E`), 64-byte startup record, 16-byte events, copy-based present. Console write `0x1107` gated on CONSOLE cap; shell calls gated on bit 0x04. |
| Userspace ABI | POSIX syscall table (fork/execve/APEXEC, mmap with W^X, futex, epoll, sockets+SCM_RIGHTS, timers) for Ring-3 user programs; native range `0x1000..`. Signal delivery frames not implemented (`-ENOSYS` documented upstream). |
| `.apapplication` | APAPP200 v2: 336-byte manifest + contiguous APEXEC/resources/metadata, Ed25519-signed (domain `PurpleOS/APAPPLICATION/v2`), key-id = SHA-256(pubkey). Kernel parser rejects v1/unknown, gaps, trailing bytes, unknown cap bits (mask 0x1F). |
| Trust policy | Creator-signed `APTRUST1` (per-app pubkey + caps ceiling hex + priority ceiling). Boot-scoped snapshot. Revocation = re-sign policy + rebuild image + reboot. Single root; no expiry/multi-root/rollback counter. |
| `.apdrv` | APDRV100 v3: 240-byte header, imports/relocs/sections, CRC-32, 512-hex RSA-2048 trailer verified by AegisDetect `verify_driver`. Loader checks ABI major (0/2/3), caps subset, bounds/overlap, entries in `.text`, W^X flag. Category `.apdrvb` bundles filter members against `driver_model` PCI devices before `load_binary()` (preserving non-PCI/virtual/FS members). |
| AegisFS | v2 on current images: ≤128 MiB, ≤256 inodes, 55-byte paths; `/System/Applications/`, user `<home>/A/` slots. Metadata journal only (no snapshots/atomic rename). |
| Existing tools | Kernel `package_gui_app.py` (ELF→APEXEC→signed bundle, canonical), `build_apdrv.py` (fixture builder, optional RSA signing), `mkaegisfs_disk` (signed image), this repo's `ap-pack`. |

## Partial / experimental

| Area | Reality |
|---|---|
| APDRV Rust pipeline | **Absent.** `build_apdrv.py` hand-assembles fixture entrypoints for a fixed module set; its docstring states they are not production hardware drivers. Real HW support is largely compiled into the kernel. No Rust-object → relocatable APDRV builder exists. |
| Driver unload/reload | Loader is idempotent on re-load (returns existing slot). No general developer unload workflow. Interrupt/DMA contracts are kernel-internal, not a stable SDK ABI. |
| GUI app FS/network | No general filesystem or socket capability for GUI-ABI apps. DNS syscall exists (ungated by cap bit, kernel resolver). Shell capability exposes a fixed command set. |
| ZYRIX | Kernel-side effort by another agent: design docs exist (`ZYRIX_PHASE0_DISCOVERY.md`, gaps G-1…G-14); no implementation in either repo yet. SDK provides validation/catalog helpers only. |
| On-target testing | Signed UEFI disk + QEMU path exists kernel-side (Creator key required). SDK host E2E covers build/format/validate only. |

## Absent (do not assume)

- Package manager / dependency resolution / install transactions on-target (ZYRIX pending).
- Multi-root trust, key expiry, hardware anti-rollback.
- App runtime: argv/environment/stdin conventions for GUI apps, IME, accessibility service, guest GPU API, general app filesystem/network grants.
- Production driver SDK ABI for interrupts/DMA.

## SDK mapping

This SDK mirrors the stable column (formats, ABI constants, loader checks),
labels the partial column honestly in templates/docs, and implements none
of the absent column. See `CAPABILITY_MATRIX.md`.
