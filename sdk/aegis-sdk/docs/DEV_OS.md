# Dev OS + `aegis compile` — run your apps on a minimal Purple OS

A developer-only execution environment for testing `.apapplication`
apps on a real Purple OS kernel, without touching production Purple OS.

## What it is

- **`SDK/devos/`** — a full copy of the kernel tree (`src/`, `boot/`,
  linker script, build scripts, needed assets) with a single cargo
  feature gate: **`dev-os`**. Production Purple OS is never modified;
  every change below exists only in this copy and only under that
  feature. The copy is workspace-isolated and its artifacts
  (`target/`, `keys/`, `build/*.img`, `devapps/*.apapplication`) are
  gitignored.
- **`aegis compile`** — the compiler pipeline:
  build app ELF → ELF→APEXEC (builtin converter, byte-identical to the
  kernel packer — verified) → assemble bundle (unsigned by default, or
  `--key`/`--dev-key`) → stage the bundle in `devos/devapps/` →
  regenerate the embedded registry → rebuild dev kernel + signed dev
  image (ephemeral dev Creator key generated on first use, gitignored)
  → optional QEMU boot (`--run`).
  **Default is staged, not pre-installed:** the bundle's bytes are in
  the image but the app is not registered or launchable until
  `zyrix install <id>` runs in the guest (that is the offline-install
  flow under test). `--embed` restores the legacy pre-installed mode
  (auto-registered at boot). The one app always baked in preinstalled
  is **`terminal`** (built from the sibling apps repo when found). A read-only SDK copy (AppImage mount) is
  automatically copied to a writable cache
  (`~/.cache/purple-studio/devos`) for the build.

```sh
aegis new app hello-world --template ui
cd hello-world
aegis compile --run        # build, stage, boot QEMU (serial stdio)
# in the dev OS shell:
zyrix list                 # staged apps show as [available]
zyrix install hello-world  # offline-install (registers just this app)
launch hello-world         # starts immediately (unsigned allowed)
```

In **Purple Studio**, Boot Dev OS renders the guest display embedded
in the app's *Dev OS display* tab (QMP screendump + input forwarding;
no detached QEMU window). Typing a different backend (e.g. `gtk`) in
the display field restores the legacy detached window.

## Safety limits (so this cannot become a daily driver)

All enforced in the devos copy under `dev-os`; none exist in production:

1. **Unsigned apps allowed (no prompt).** Launching a staged bundle
   whose signer is not in the trust policy is allowed immediately in
   dev-os (logged on serial). The previous ≤60 s serial confirmation
   prompt made GUI launches appear frozen for a minute — it is gone.
   Capability/priority ceilings still apply. This relaxation exists
   only under the `dev-os` feature in the SDK copy.
2. **No user installs via syscalls.** `0x1113/0x1114` (install/remove)
   still return `-EPERM` in dev-os. The one install path is the
   offline shell builtin below.
3. **ZYRIX offline-only, staged by default.** `zyrix list` shows
   staged bundles as `[available]`; `zyrix install <id>` registers
   exactly that app (launch before install is rejected); online
   repositories are explicitly disabled. No network fetching exists.
4. _(Removed per owner request 2026-12-15 — no session time limit.)_
5. **Loud marking.** Boot banner says `DEV-OS BUILD — FOR DEVELOPMENT
   ONLY` on serial, and the compositor draws a permanent
   `PurpleOS-Dev Build - For Dev use only` watermark pill in the
   bottom-right of the guest screen (draw-only: not a window, cannot
   block clicks, cannot be removed by guest apps). Images are
   `build/dev-*.img` from the SDK copy.
6. **No PIN enrollment gate.** First-run PIN enrollment is skipped in
   dev-os (and the PIN KDF rounds drop to 100) — the 100k-round
   derivation in emulation made registration feel hung. Production
   enrollment is unchanged.
6. **Ephemeral dev trust root.** The dev image is signed with a
   generated dev Creator key kept in `devos/keys/` (gitignored). It
   verifies dev images only; it cannot sign production artifacts, and
   production keys are never used here.

## How the dev image boots

`aegis compile` reuses the kernel's proven dev flow inside the copy:
ephemeral RSA key → modulus synced into the copy's `creator.rs` →
`build_aegis_efi.py --development --kernel-feature dev-os` →
`mkaegisfs_disk` (signed system volume incl. `cmd.dtbase`) →
`build_uefi_disk.py --development`. QEMU boots it with OVMF (found in
`/usr/share/OVMF` or `/usr/share/edk2/x64`; override display/memory via
`--display`, `--memory`, `--qemu-args`). A direct-boot synthetic
memory map also exists in the copy (`dev-os` feature) for future
`-kernel` experiments, but the supported path today is the UEFI image
above — QEMU's `-kernel` rejects ELF64 multiboot1.

## What was changed in the copy (complete list)

| File | Change (all `#[cfg(feature = "dev-os")]`-gated) |
|---|---|
| `Cargo.toml` | `dev-os` feature; standalone `[workspace]`; path deps to `aegis3d`, `rust-glass`, `purple-glass`; `zyrix-kernel` (default) and `iommu-enforce` features |
| `src/main.rs` | Dev banner + synthetic MultibootInfo fallback (direct boot) |
| `src/security/aegis_detect.rs` | Skip halt when no system volume (embedded-only) |
| `src/kernel/app_runtime.rs` | Embedded bundle byte source gated on zyrix registration, unsigned allowed without prompt, `--embed`-only boot merge, `SYS_INSTALL_APP`/`SYS_REMOVE_APP`/`SYS_ZYRIX_DISPATCH` return `-EPERM`, single-id `dev_register` |
| `src/kernel/desktop_lock.rs` | dev-os: skip first-run PIN enrollment, reduced KDF rounds (100) |
| `src/compositor/pipeline.rs` (+ `mod.rs` `ui::lock::render` path) | dev-os watermark pill, draw-only, bottom-right |
| `src/kernel/dev_apps.rs` (+ generated) | Embedded registry (generated by `aegis compile`) |
| `src/kernel/shell.rs` | `ring0:zyrix` target routed to offline-only `do_dev_zyrix()` under `dev-os` |
| `src/crypto/creator.rs` | Modulus synced to ephemeral dev key by `aegis compile` (restored to pristine in repo) |
| `boot/uefi/main.rs`, `scripts/*.py` | Synced from kernel repo (incl. 192 GiB memory-map handoff and `generate_cmd_dtbase.py`) |

_2026-12-24 sync note:_ `sdk/aegis-sdk/devos/src/` is synced with the
main x86_64 kernel tree (incl. `glassy/`, `ui/`, `zyrix/`, 192 GiB PMM/VMM,
`apdrv` hardware-matched bundle filtering, `virtio_gpu` scanout resize +
BGRT splash, and `monitor_snapshot` deadlock fix). Obsolete devos-only
files (`compositor/help.rs`, `compositor/debugger.rs`, `net/firewall.rs`)
were removed. Verified with `cargo check` both with and without
`--features dev-os`.

## Verified end-to-end (QEMU, this machine)

`aegis compile` on a template UI app and a console app each produced a
booting dev image. Current staged flow verified live against a
freshly compiled purple-files image (serial harness): boot skips PIN
enrollment → `zyrix list` shows `purple.files [available]` → bare
`launch` rejected as not installed → `zyrix install` registers it →
`launch` starts immediately (`Application started, PID …`, unsigned
allowed) → QMP screendump shows the watermark pill bottom-right.
APEXEC bytes from the builtin converter are byte-identical to the
kernel Python converter for the same ELF (SHA-256 compared).

## Limits of the dev OS itself

- Apps still need the GUI capability bit to launch (kernel rule,
  unchanged) — console-only bundles are rejected as in production.
- No filesystem/network grants beyond production ABI v1 (see
  `PURPLE_OS_AND_ABI.md`); dev-os relaxes *signature trust*, not caps.
- The dev Creator key is per-checkout; images don't transfer trust to
  other machines' dev copies (regenerate + recompile there).
- This is a development aid, not a distribution: never ship dev images
  as Purple OS releases.
