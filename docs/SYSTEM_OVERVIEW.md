# Purple OS / Aegis64 — Complete System Overview

This is the entry document for Purple OS: what it is, how it boots, how
the kernel is organized, how applications and drivers load, how trust
works, and how to build and test it. For dated change history see
`STATUS.md`; for the authoritative filesystem format see
`docs/AEGISFS_V3_CONTRACT.md`; for the driver ABI see
`docs/DRIVER_ABI.md`.

---

## 1. What Purple OS is

Purple OS is an independent, native-first 64-bit operating system
written from scratch in **pure bare-metal Rust** (`#![no_std]`,
`#![no_main]`, target `x86_64-unknown-none`). There is no C runtime, no
dynamic linker, and no borrowed kernel: scheduler, memory manager,
filesystems, network stack, window server, shell, crypto, and drivers
are all in-tree Rust (`src/`, ~93k lines) plus a small UEFI bootloader
(`boot/`, ~800 lines).

| Name | Meaning |
|---|---|
| **Aegis64** | The kernel |
| **AegisSched_64** | The multi-core preemptive scheduler |
| **AegisFS** | The native filesystem (unified v2/v3/v4 driver, current format v4) |
| **AegisDetect** | Cryptographic boot/app verification authority |
| **APDRV v3** | Dynamically loadable driver modules (`.apdrv` / `.apdrvb`) |
| **APEXEC** | Application executable container inside `.apapplication` bundles |
| **ZYRIX** | Native software lifecycle / package manager |

This repository holds the OS, its interfaces (GUI ABI, driver ABI,
SDK), and packaged artifacts. Application *sources* (Files, Terminal,
Settings, Monitor, VLC, Firefox/Gecko port) live in the sibling
**Aegis_Purple-Applications** repository — see
`docs/APP_REPOSITORY_SEPARATION.md`. Nothing in this repo needs an
application source tree to build the kernel.

## 2. Boot chain

```
UEFI firmware
  └─ ESP (FAT partition): AegisX64.efi            (boot/uefi, PE/COFF)
       ├─ reads /System/Kernel/kernel.elf + kernel.sig from AegisFS
       ├─ verifies RSA-2048 signature with the embedded Creator modulus
       └─ jumps to kernel entry (_start → _start_rust, src/main.rs)
            ├─ CPUID/feature discovery, PMM from UEFI memory map
            ├─ GDT/IDT, PIC, PIT timer, SMP AP startup (up to 8 CPUs)
            ├─ PCI enumeration + PurpleDetect hardware inventory
            ├─ mount AegisFS system volume; AegisDetect boot policy
            │    (component manifest if present, cmd.dtbase signature)
            ├─ APDRV boot drivers load from /System/Drivers/*.apdrv
            ├─ network init (no NIC identity until a driver binds)
            ├─ framebuffer + compositor bring-up, desktop first frame
            └─ AegisShell 2.5 prompt on serial + desktop session
```

Security note: the kernel refuses to run unless loaded from
`/System/Kernel` by the stub (`AegisX64 native UEFI disk loader
detected` in the boot log). With the `signed-components` feature it
additionally requires a Secure Boot handoff flag; development images
(`--development`) permit Secure Boot to be off.

## 3. Kernel architecture (`src/`)

| Area | Files | Role |
|---|---|---|
| Entry/init | `main.rs`, `boot.s` | boot sequencer, milestone logging |
| Scheduler/tasks | `kernel/task.rs`, `kernel/smp.rs`, `arch/` | preemptive SMP scheduler (global spinlock, per-CPU current slots, 4 priority tiers), fork/execve, native app tasks |
| Syscalls | `kernel/syscall.rs`, `kernel/posix.rs`, `kernel/purple_abi.rs` | Linux x86-64 syscall surface (203 defined / 202 dispatched / 201 functional) + Purple native ABI (`0x1000..=0x10CF`, incl. Voidgate category 12) + GUI ABI (`0x1100..=0x1120`) + ZYRIX dispatch (`0x111f`) |
| Memory | `mm/pmm.rs`, `mm/vmm.rs` | dynamic physical bitmap allocator (up to **192 GiB**, zero `.bss` bloat, `< 4 GiB` DMA helper), 4-level paging with >4 GiB 1 GiB/2 MiB identity-map extension, per-process PML4, MMIO identity maps, W^X enforced for modules |
| Filesystem | `fs/aegisfs_v4.rs`, `fs/vfs.rs`, `fs/{ext2,fat,iso9660,ramfs,gpt}.rs` | AegisFS v2/v3/v4 driver (see §4), unified VFS over `/System`, `/Users`, `/dev`, `/proc`, `/tmp`, block devices |
| Drivers | `drivers/` | PCI enumeration, serial, PS/2 keyboard/mouse; **USB** xHCI/UHCI/EHCI + HID keyboard/mouse/tablet, CDC-ACM serial, USB Audio Class 1; **storage** AHCI/ATA PIO/NVMe, ATAPI CD-ROM, 82077AA floppy, SDHCI SD/SDHC/SDXC, Virtio-SCSI; **NICs** e1000/RTL8139 (also genuine APDRV modules), e1000e 82574L, NE2000/DP8390, PCnet32; **Virtio** GPU, 9P, balloon, input, IOMMU, RNG, serial console, vsock, sound; **display** Bochs VBE, Cirrus GD5446, QXL, ramfb, VMware SVGA II; Intel GPU bring-up; **platform** ACPI HPET, PIIX4/ICH SMBus, TPM 1.2/2.0 (TIS/CRB), Intel 6300ESB watchdog; battery/EC; audio facade over Intel HDA, AC'97, Virtio-Sound, ES1370, SB16 (`docs/AUDIO_DRIVERS.md`). Per-driver verification tiers: `docs/PURPLE_OS_DRIVER_SUPPORT_MATRIX.md` |
| IOMMU | `drivers/iommu.rs` | Intel VT-d (DMAR) driver: DRHD discovery, root/context tables, second-level DMA translation, register-based invalidation, shared identity domain for enumerated PCI functions. Translation stays **off by default**; opt-in `iommu-enforce` build feature until a QEMU run proves full device coverage |
| Glassy Engine | `glassy/`, `compositor/glassy_bridge.rs` | native liquid-glass material/interaction/animation engine: shared fixed-step clock, 8-preset material registry, surface store, capability-aware render tiers, 16 subengines; drives dock lift/chrome/bounce and window dragging; read-only Ring-3 query `0x1120` (`docs/GLASSY_ENGINE.md`) |
| Module loader | `kernel/apdrv.rs`, `kernel/ksym.rs` | APDRV v3 loader with hardware-matched `.apdrvb` bundle member filtering (see §6), kernel symbol import table |
| Network | `net/` | Ethernet II, ARP, IPv4 + IPv6/NDP, ICMP/ICMPv6, UDP (dual-stack), TCP (streams API), DHCP, DNS (A/AAAA), SNTP, TLS client primitives + SHA-512, HTTPS roots verification; signed Voidgate dispatch hooks |
| GUI | `compositor/`, `ui/`, `third_party/rust-glass` | software window server: windows, dock, panels, lock screen (first-run PIN enrollment), virtual text console menus; rust-glass-rendered top bar, desktop card, lock foreground and shared glass primitive; GUI client ABI in `compositor/client.rs` + `sdk/gui/` |
| Graphics 3D | `drivers/aegis3d.rs`, `drivers-modules/aegis3d/` | Aegis3D resource/command/fence service, software rasterizer, shader IR, Virtio-GPU, Intel/Adreno bring-up primitives; native GPU syscall `0x1008` |
| Shell | `kernel/shell.rs` | AegisShell 2.5 (MS-DOS + POSIX hybrid). **Every user-facing command comes from `/System/CLI/cmd.dtbase`** (generated from `scripts/generate_cmd_dtbase.py`, Creator-signed) — see `AGENTS.md`: never hardcode command lists |
| Security | `security/aegis_detect.rs`, `crypto/` | RSA-2048/SHA-256 verification, boot policy, APDRV signature checks, app bundle verification, repository-index verification for ZYRIX; platform TPM (TIS/CRB) driver is present but not yet a trust root; VT-d DMA isolation is opt-in (`iommu-enforce`) |
| ZYRIX | `zyrix/` | package-manager core (see §8) |
| Apps runtime | `kernel/app_runtime.rs`, `apexec.rs`, `apapplication.rs` | bundle parsing/verification, launcher catalog, APEXEC image loader (native ABI v1 startup record; the ABI v2 Linux startup was retired with ALCE), user-app install into `/Users/<acct>/A/` |

Locking rule of thumb discovered the hard way: scheduler/compositor
locks are spinlocks with interrupts disabled on acquire. Code that
terminates a task must let it unwind through its own syscall return
(deferred kill, §6) — terminating a task mid-syscall strands its locks.

## 4. AegisFS (format locked)

Authoritative contract: `docs/AEGISFS_V3_CONTRACT.md`; handoff:
`AI_RESUME_AEGISFS_V4.md`. One unified driver (`src/fs/aegisfs_v4.rs`)
reads/writes **v2, v3, and v4** volumes:

- **v2** — flat geometry, journaled block writes (one logical block per
  transaction, copy-on-write staging), inode CRCs, read-only integrity
  checker. Builder default historically.
- **v3** — in-place upgrade from v2; adds extension superblock with
  feature bits (snapshots, compression), generation counter, alternate
  metadata selector, snapshot table. LZSS whole-file compression via
  transactional publish; audit snapshot capture/restore is
  non-consuming.
- **v4** — u64 geometry (64 TiB volume / 8 TiB file), segmented bitmap
  directory, 4-level tree file mapping (legacy-mapped files readable,
  writes require per-file copy migration — no in-place converter),
  63-entry journal, sparse-aware copy, interval-based bounded-memory
  validation. Snapshot pointer-page **and** legacy-table COW.

Integrity evidence is RAM-disk fault injection + QEMU flush semantics
(`run_journal_fault_tests`, cases #1–#40) — **not** hardware
power-loss proof. Do not change the format without explicit
authorization.

## 5. Applications

Applications ship as **`.apapplication` bundles**: a signed container
(APPLICATION_SPECIFICATION) holding an APEXEC ELF image plus metadata
(identity, capabilities, size, resources). Boot catalog:

- System apps live in `/System/Applications/`; the kernel builds the
  launcher catalog **only** from Creator-signed `trust.policy`
  (APTRUST1) entries whose bundle file exists. A bundle without a
  policy entry is invisible (this bit Terminal until its entry was
  added — see `STATUS.md` Dec 15).
- User apps live in `/Users/<account>/A/<slot>.apapplication` with an
  `A/index` (`USERAPPS1` format); installable at runtime from the
  home folder (Purple Files `0x1113`), still verified against the
  system policy. There are **no unsigned exceptions** — the former
  preinstalled unsigned VLC user copy was removed with the VLC
  preinstall (2026-12-15).
- Capabilities are enforced at verify time (GUI/CONSOLE/SHELL bits,
  priority ceiling); AegisDetect is the only decision point.
- The packer (`scripts/package_gui_app.py`) enforces the loader
  contract: high-base (≥ 2^39) ET_EXEC images, ≤16 PT_LOADs, stack
  ≤ 1 MiB, native ABI v1 only (the former ABI v2 Linux startup is retired;
  `argv`/`envp` are currently ignored by `execve`).

Current system set: Terminal, Purple Files, Purple Settings,
Purple Monitor (sources in the applications repo). Firefox/Gecko is
canonical there too, frozen at the FreeType wall — not in this image.

## 6. Drivers: compiled-in core + dynamic APDRV modules

Two tiers coexist deliberately:

1. **Compiled-in** (`src/drivers/`): serial console, PCI enumeration,
   PS/2 keyboard/mouse, xHCI, AHCI/ATA/NVMe storage, NICs,
   framebuffer/GPU fallback, battery/EC. These are boot-critical or
   chicken-and-egg (APDRV logs go to serial, etc.).
2. **Dynamic APDRV modules** (`/System/Drivers/*.apdrv`, plus
   `.apdrvb` category bundles staged instead when present): signed
   machine-code modules loaded at boot by `apdrv::init()`, matched by
   category/PCI identity, relocated (ABS64/32/PC32/PLT32), mapped
   W^X into kernel space, called via `init/probe/ioctl/fini` entries.
   Imports resolve by name from the ksym table (24 slots in
  `src/kernel/ksym.rs`, incl. ABI v2 `pci_find_bar0`, `mmio_map_range`,
  `dma_alloc_coherent/free`, `log_str`, port-I/O and `memcpy/memset/memmove`).
  Boot loading is **data-driven discovery**: the loader lists
  `/System/Drivers/` in name order and loads every `*.apdrvb` bundle
  (dual-signed: bundle first, then per-member) and legacy standalone
  `*.apdrv`; there is no compiled-in bundle table, so adding a driver
  or category never needs a kernel rebuild. PCI binding probes in
  specificity order (exact vendor:device > wildcard), so a fixture
  cannot shadow a genuine exact-match driver. See `docs/DRIVER_ABI.md`
  and `docs/APDRVB_FORMAT_SPECIFICATION.md`.

**ABI v2** (header `reserved` = major | capabilities<<16) adds
capability negotiation and named exports. The Intel e1000 NIC is the
first genuine migration: `drivers-modules/e1000/` is an independent
Rust crate packaged by `scripts/build_driver_apdrv.py`, loaded from
disk, probe-bound to 8086:100E/100F/10D3, and preferred by the
network stack via `apdrv::net_ops()`; no e1000 code remains in the
kernel. The other boot packages (cpu/ram/filesystems/storage/input/
gpu/network/audio/usb) are still **fixture modules** from
`scripts/build_apdrv.py` — real work for those classes remains
compiled-in. RTL8139 is the second genuine module
(`drivers-modules/rtl8139/`, polling PIO, port-I/O ksym exports);
compiled-in `src/drivers/e1000.rs` is deleted, compiled-in RTL8139
remains as fallback. The old first-match-wins probe bug is **fixed**
(specificity-ordered probing + network fixture retargeted to RTL8139);
what remains pending is the Creator-signed QEMU proof that the genuine
modules bind and pass MAC/TX/RX — do not claim module network service
until that run exists. Full spec: `docs/DRIVER_ABI.md`.

**Driver ABI v3 foundation (2026-12-16):** metadata/match tables, device
handles, IRQ/MSI-X, DMA mapping, signed firmware loading, a block-operations
vtable and a driver SDK (`drivers-modules/sdk/`). The first Wave 1 drivers
are `virtio-blk` (`drivers-modules/virtio-blk/`) and `virtio-net`
(`drivers-modules/virtio-net/`), runtime-tested with
`scripts/test_qemu_virtio_drivers.py`. The remaining device classes,
boot-core refactor and real-hardware HIL in `docs/DRIVER_EXPANSION_PLAN.md`
are still planned.

Missing, corrupt, unsigned, or ABI-incompatible modules fail closed
at load (logged + counted) and boot continues on compiled-in
fallbacks. Runtime unload exists but is **not yet safe** (no IRQ/DMA
quiescing) — boot-time loading is the supported lifecycle.

## 7. Networking & TLS

Pure-Rust L2–L4: Ethernet II framing, ARP cache, IPv4 static config
plus DHCP client acquisition (shell `ip`/`network` commands via
cmd.dtbase), ICMP echo, UDP, TCP (datagram send/recv plus session
`TcpStream` connect/send/recv/eof/close, max 4 sessions), DNS
resolution, and a fail-closed **TLS 1.3 client** (`tls.rs`,
`tls_prim.rs`, `sha512.rs`, RSA in `crypto/`): X25519 +
ChaCha20-Poly1305-SHA256 only, RSA-2048/4096 + ECDSA chains to the
AegisDetect-authenticated `/System/Network/https-roots.pem` (staged
only with `--https-roots`), SAN/SNI/validity checks, no plaintext
fallback. NIC selection order: bound APDRV network module → compiled-in
NIC (RTL8139, e1000e, NE2000, PCnet32) → none (loopback tests remain internal). MTU 1500. Full
reference: `docs/NETWORKING_AND_TLS.md`.

The stack also has **IPv6/NDP** (`ipv6.rs`, `icmpv6.rs`, `ndp.rs`,
`addr.rs`; SLAAC, link-local EUI-64, echo, NS/NA/RA, AAAA DNS),
**SNTP** internet time (`sntp.rs`, disciplining the clock TLS validity
uses), **dual-stack sockets** (AF_INET6 accepts v4-mapped destinations),
and the signed **Voidgate** service firewall dispatch
(`sys_services.rs`; engine modules in `services-modules/voidgate/`).
The Ring-3 **`purple-net`** engine in
`sdk/aegis-sdk/libraries/purple-net/` carries TLS 1.2/1.3, HTTP/1.1,
HTTP/2 + HPACK, HTTP/3 + QUIC v1 + QPACK, WebSocket and a service core;
`netd` is the example daemon over POSIX sockets. Status and the
kernel/userspace boundary: `docs/USERSPACE_NETWORKING.md`.

## 8. ZYRIX package manager

Kernel-side implementation in `src/zyrix/` (feature `zyrix-kernel`,
default on): identity/versioning, bounded metadata codec, version
constraints, resolver, repository index/schema codecs, transaction
FSM, and a kernel coordinator/store/dispatch (`SYS_ZYRIX_DISPATCH
0x111f`). Trust model is strict: AegisDetect stays the sole
verification authority (repo indexes are Creator-signed metadata;
package trust is still per-bundle `verify_application`); ZYRIX never
re-parses policy itself (it consumes `app_runtime` trust snapshots +
policy epoch). On-disk state lives in `/System/Zyrix/` (manifest-
excluded, runtime-mutable, self-verifying). Shell exposes read-only
ZYRIX commands through the standard cmd.dtbase path. Design docs:
`docs/ZYRIX_PHASE0_DISCOVERY.md`, `docs/ZYRIX_IMPLEMENTATION_PLAN.md`.

## 9. Building and testing

```bash
cargo check --target x86_64-unknown-none          # fast kernel type-check
python3 scripts/build_aegis_efi.py --build-kernel --development \
  --signing-key keys/creator_private_key.pem     # kernel + loader + kernel.sig
python3 build/mkaegisfs_disk target/system.img --format v4 \
  --signing-key keys/creator_private_key.pem \
  --applications-dir build/applications \
  --kernel target/x86_64-unknown-none/debug/aegis64 \
  --kernel-signature target/kernel.sig           # system volume (omit
                                                 # --user-applications-dir for none)
python3 scripts/build_uefi_disk.py --development \
  --loader target/Aegisx64.efi --system-disk target/system.img \
  target/purpleos-uefi.img target/purpleos-esp.img
```

Creator-key passphrase: the key is encrypted; scripts read
`AEGIS_CREATOR_KEY_PASSPHRASE` env or `keys/creator_key.txt`
(never commit either). For sandboxed tests, the ephemeral-key
workflow in `AI_RESUME_AEGISFS_V4.md` applies (patch modulus,
sign test artifacts, **restore byte-identically and delete the
ephemeral key** afterward).

Guest verification layers: `native test` (25 subsystem checks incl.
AegisFS fault cases #1–#40 as test 21), `ring3 test` (userspace
fork/execve/IPC/socket exercise), `scripts/test_qemu_posix.py`
(12/12 core + 15/15 extended), `posix test` in-shell. Expected native
result: **24/25** (raw network telemetry 6/10 is a known pre-existing
failure). CI: `.github/workflows/purple-os-ci.yml`.

Boot the finished image:

```bash
cp firmware/uefi/OVMF_VARS.4m.fd /tmp/OVMF_VARS.fd
qemu-system-x86_64 -machine q35 \
  -drive if=pflash,unit=0,format=raw,readonly=on,file=firmware/uefi/OVMF_CODE.4m.fd \
  -drive if=pflash,unit=1,format=raw,file=/tmp/OVMF_VARS.fd \
  -drive file=target/purpleos-uefi.img,format=raw,index=0,media=disk \
  -snapshot -m 256M -smp 4
```

First boot on a fresh volume requires desktop PIN enrollment
(4–12 digits, entered twice).

## 10. Repository map

| Path | Contents |
|---|---|
| `src/` | kernel (see §3) |
| `boot/uefi/` | AegisX64 UEFI loader |
| `build/mkaegisfs_disk` | AegisFS image builder (v2/v3/v4) |
| `build/drivers_apdrv/`, APDRV bundles | signed driver modules staged to `/System/Drivers/` |
| `build/applications/` | packaged system-app bundles + trust policy (artifacts, not source) |
| `build/cmd.dtbase` | generated+Creator-signed command database (never hand-edit) |
| `drivers-modules/` | independently built driver crates (e1000, rtl8139, aegis3d, virtio-blk, virtio-net, `sdk/`) |
| `services-modules/` | signed `.apsvc` service sources (Voidgate policy/conntrack/ratelimit/logging/persistence engine) |
| `third_party/rust-glass/` | vendored rust-glass kernel UI toolkit + `purple-glass` Aegis64 adapter (integration in `src/ui/`) |
| `sdk/` | OS-owned interfaces: `gui/` ABI, `purple_crt/`, `rust_std_aegis64/`, `aegis-sdk/` (DevOS + Purple Studio + aegis CLI + `purple-net` + `purple-application-api`) |
| `scripts/` | build/sign/test tooling (`build_apdrv.py` fixtures, `build_driver_apdrv.py` genuine-module packager, `build_voidgate_services.py`, `test_qemu_virtio_drivers.py`, `stage_https_roots.py`, `purpleos-aegis64` full pipeline) |
| `docs/` | specs & contracts (this file is the map; `STATUS.md` is the changelog) |
| `assets/` | fonts/icons/wallpapers staged into the image |

## 11. Known limitations (honest list)

- **Genuine NIC modules unverified end-to-end:** the probe-binding
  precedence bug is fixed (specificity-ordered probing), but the
  Creator-signed QEMU run proving e1000/RTL8139 binding + MAC/TX/RX
  is still pending — see `docs/DRIVER_ABI.md` Known issues.
- **Runtime driver unload unsafe** (no interrupt/DMA quiescing).
- **APDRV fixtures** for cpu/ram/storage/input/gpu/network/audio/usb
  are synthetic entry stubs; real functionality is compiled-in.
- **Signal delivery:** `rt_sigreturn` is `-ENOSYS` (no signal frames
  yet); `fork`/`execve` are real but single-process-oriented.
- **Networking:** IPv4/IPv6 and dual-stack sockets are implemented;
  the Ring-3 `netd` daemon is proven for local request/response, but
  real HTTPS from the daemon inside QEMU is not yet proven (the QEMU
  e1000 module receives no packets). Kernel TLS remains in use by the
  shell and ZYRIX until that migration is proven. HTTPS roots are only
  available when staged and AegisDetect-authenticated.
- **GPU 3D:** Aegis3D's verified backend is the software rasterizer;
  Virtio-GPU 2D scanout is verified in a local QEMU build. Intel
  forcewake/GGTT readback is verified on Iris Xe hardware, but command
  execution and hardware Shader/render submission remain pending;
  Adreno needs firmware/SMMU bring-up. No hardware 3D claim is made.
  USB mass-storage/SD paths exist but are inactive. Filesystem ACL
  isolation between user homes is unimplemented.
- **Verification depth:** durability evidence is RAM-disk fault
  injection + QEMU semantics, not hardware power-loss testing.

## 12. Security model, experimental subsystems, and document index

Trust boundaries (Creator key, boot chain, accounts/PIN/sudo, app
trust, capability gating, driver/network trust, explicit non-claims)
are specified in `docs/SECURITY_MODEL.md`. Advanced but partially
integrated kernel subsystems (topology scheduler, gaming mode, health,
event bus, updater, eBPF core, io_uring core, hypervisor probe,
livepatch, containers) are inventoried with exact wiring status in
`docs/EXPERIMENTAL_SUBSYSTEMS.md` — several are compile-present cores
with **no userspace ABI yet**; do not claim them as features.

| Topic | Document |
|---|---|
| Boot trust / signing workflow | `docs/AEGISDETECT_BOOT_TRUST.md`, `docs/SECURITY_MODEL.md` |
| AegisFS format (authoritative) | `docs/AEGISFS_V3_CONTRACT.md` (+ `AI_RESUME_AEGISFS_V4.md` handoff) |
| Image root layout (actual builder output) | `docs/PURPLE_OS_DIRECTORY_STRUCTURE_SPECIFICATION.md` |
| App bundle / executable formats | `docs/APAPPLICATION_SPECIFICATION.md`, `docs/APEXEC_FORMAT_SPECIFICATION.md` |
| GUI ABI (calls `0x1100–0x1120`) | `docs/PURPLE_GUI_ABI.md`, `docs/AEGIS64_USERSPACE_ABI.md` |
| Glassy Engine (UI materials/animation) | `docs/GLASSY_ENGINE.md` |
| Audio driver backends | `docs/AUDIO_DRIVERS.md` |
| POSIX surface | `docs/POSIX_CONFORMANCE_MATRIX.md` |
| Driver ABI / modules / binding | `docs/DRIVER_ABI.md`, `docs/APDRV_FORMAT_SPECIFICATION.md` |
| APDRVB bundles / categories | `docs/APDRVB_FORMAT_SPECIFICATION.md`, `docs/DRIVER_CATEGORIES.md` |
| Networking + TLS | `docs/NETWORKING_AND_TLS.md` |
| Userspace networking (`purple-net`) | `docs/USERSPACE_NETWORKING.md` |
| Audio drivers and blockers | `docs/AUDIO_DRIVERS.md` |
| Aegis3D architecture / ABI / provenance | `docs/AEGIS3D_ARCHITECTURE.md`, `docs/AEGIS3D_ABI.md`, `docs/AEGIS3D_PROVENANCE.md` |
| rust-glass kernel UI toolkit (vendored) | `third_party/rust-glass/KERNEL_UI_GUIDE.md`, `third_party/rust-glass/PURPLE_PORT.md` (Aegis64 integration in `src/ui/`; adapter crate `purple-glass`) |
| Driver expansion plan | `docs/DRIVER_EXPANSION_PLAN.md`, `docs/DRIVER_ABI.md` |
| ZYRIX formats + dispatch | `docs/ZYRIX_FORMATS.md`, `docs/ZYRIX_IMPLEMENTATION_PLAN.md`, `docs/ZYRIX_PHASE0_DISCOVERY.md` |
| User/user separation | `docs/USER_SEPARATION.md` |
| Firewall (VOIDGATE) | `docs/VOIDGATE_FIREWALL_DESIGN.md` (design; signed `voidgate.core` service dispatched by `src/kernel/sys_services.rs`) |
| Desktop design history | `docs/DESKTOP_FEATURE_FOUNDATIONS.md`, `docs/DESKTOP_VISUAL_ARCHITECTURE.md`, `docs/PURPLE_DESKTOP_*.md` |
| App repo split | `docs/APP_REPOSITORY_SEPARATION.md` |
| Status / changelog / tests | `STATUS.md`, `TESTING.md`, `docs/CHANGES-2026-12-15.md` (snapshot) |
| Kernel design notes | `ARCHITECTURE.md`, `MEMORY_DESIGN.md`, `SCHEDULER_DESIGN.md` |
