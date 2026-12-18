# PurpleOS Application Source Repository Separation

Established 2026-12-13. This document is the ownership contract
between the two repositories:

> **Still current (2026-12-16).** Since establishment: ZYRIX kernel
> landed here (`src/zyrix/`) while its future Package Center GUI
> belongs to the applications repo; the SDK copy under `sdk/aegis-sdk/`
> (DevOS + Purple Studio + `aegis` CLI) is OS-owned interface/tooling,
> not application source — see `sdk/aegis-sdk/docs/DEV_OS.md`.

- **This repository** (`PurpleOS-Aegis_64`): the operating system —
  kernel, bootloader, drivers, filesystems, security/trust
  infrastructure, core services, the application ABI and loader, and
  the build/packaging infrastructure that consumes application
  packages.
- **Applications repository** (`Aegis_Purple-Applications`): canonical
  source for every non-essential application, regardless of size,
  language, dependencies, or resources. There is no size exception
  and no vendoring/submodule loophole.

The OS owns its interfaces; applications own their implementations.
Packaged `.apapplication` artifacts staged in `build/applications/`
are distribution artifacts, not
canonical source, and remain governed by the packaging architecture
(Creator-signed trust policy + AegisDetect verification).

## Classification rule

Components are classified by actual dependency/boot requirements,
never by directory name or to avoid migration. Essential = the OS
cannot boot or provide its core services without it.

## Inventory (2026-12-13)

### A. Essential OS components retained here

| Component | Rationale |
|---|---|
| `src/` kernel, `boot/` loader, drivers, `src/fs/` (incl. unified AegisFS v2/v3/v4 driver `src/fs/aegisfs_v4.rs`), `src/kernel/` services, compositor/launcher infrastructure | The operating system itself |
| `sdk/gui/` (Purple GUI ABI headers, linker script, Inter rasterizer copy) | OS-owned application interface/abI; applications consume it |
| `sdk/purple_crt/` | C runtime shim (libc/pthread ABI) shared infrastructure |
| `sdk/rust_std_aegis64/` | Rust std PAL/toolchain integration for the target |
| `build/mkaegisfs_disk`, UEFI packager, `scripts/package_gui_app.py`, signing/staging scripts | OS build & packaging infrastructure |
| `build/applications/*.apapplication`, `trust.policy*` | Packaged artifacts (not source) |

### B. Non-essential applications — canonical source in applications repo

| Application | Main-repo location (removed) | Canonical location |
|---|---|---|
| Purple Files | `Apps Sources/Purple Files/` | `applications/purple-files/` |
| Terminal | `Apps Sources/Terminal/` | `applications/purple-terminal/` |
| System Monitor | `Apps Sources/purple-monitor/` | `applications/purple-monitor/` |
| Purple Settings | `Apps Sources/purple-settings/` | `applications/purple-settings/` |
| VLC | `Apps Sources/VLC/` (+ `Vlc-rust` symlink) | `applications/vlc/` (migrated 2026-12-13) |
| Firefox/Gecko port | `sdk/gecko/`, `sdk/aegis64-sysroot/` scripts, `sdk/purple_gecko_shim/`, `sdk/purple_gecko_vendor/`, `sdk/purple_std_probe/` | `applications/firefox/` (+ `sdk/` components migrated 2026-12-13) |

None of these is required to boot or run core OS services; each is an
ordinary user application launched through the trust-policy catalog.
Removing any one does not affect kernel boot (verified: kernel
`cargo check` unaffected; these trees were never kernel inputs).

### C. Ambiguous / retained build material (documented blockers)

- `sdk/aegis64-sysroot/src/` — untracked upstream musl/LLVM source
  and tarballs used as Gecko sysroot build inputs (~164k files).
  Tracked sysroot scripts/headers migrated to the applications repo;
  the untracked input tree was **not deleted** (untracked-file rule):
  delete only on explicit authorization, or relocate with the Gecko
  build working copy.
- `gecko-src/` — gitignored upstream Firefox checkout (build input).
  Since the 2026-12-14 consolidation, the **complete modified source
  tree is canonical Git-owned source in the applications repository**
  (`applications/firefox/gecko-src/`, upstream 162.0 + patches
  applied). This local checkout is retained only as a build working
  copy so the frozen objdir (`gecko-src/firefox/obj-*/`, 12 GB tree
  total) stays resumable in place; never commit it here, and delete
  the source files here only together with deciding the objdir's fate.
  The tracked Firefox port docs that formerly lived here
  (`docs/firefox_rustification/`, `AI_RESUME.md`) were removed in the
  same consolidation; canonical copies are in the applications repo.

## Build integration

Application sources are consumed from the sibling applications
checkout by default (`$PURPLE_APPS_DIR`, default
`../Aegis_Purple-Applications/applications`):

- `scripts/purpleos-aegis64` builds each catalog app from
  `$PURPLE_APPS_DIR/<app>/build.sh` with `PURPLE_OS_ROOT` pointing at
  this repo (linker script + packer interfaces).
- `scripts/sign_and_stage_apps.sh` stages built bundles from
  `$PURPLE_APPS_DIR/<app>/build/` into `build/applications/`.

If the applications checkout is absent, app builds are skipped by the
driver script (no `build.sh` found) rather than failing the OS build;
prebuilt artifacts in `build/applications/` remain usable.

## Supported checkout layout

```
<workspace>/
  PurpleOS-Aegis_64/                 # this repository (OS)
  Aegis_Purple-Applications/         # applications repository (sibling)
    applications/<app>/              # canonical application sources
```

`PURPLE_APPS_DIR` overrides the applications location (default:
sibling `../Aegis_Purple-Applications/applications` relative to this
repo). If the applications checkout is absent, the OS build driver
skips application builds (no `build.sh` found) and the signing/staging
script will fail on its `cp` steps — the kernel itself builds and
boots without it, falling back to prebuilt artifacts already staged
in `build/applications/` when present. No submodule or vendored copy
is used or permitted as a substitute.

## Contributor workflow

- Application source changes (new features, bug fixes, resources,
  tests, manifests) are made **in the applications repository**,
  on its `main` branch, under `applications/<app>/`.
- OS-side changes that applications depend on (ABI headers in
  `sdk/gui/`, linker script, packer, kernel loader/verifier) are made
  **here**.
- A change that needs both sides lands as one commit in each repo,
  referencing the counterpart commit.
- **Never reintroduce application source trees into this repository**
  (no `Apps Sources/` revival, no vendored copies, no archive
  embedding). If a component seems to belong here, classify it by
  boot/dependency necessity per the rule above and record the
  rationale in this document before adding it.

## Build / sign / stage workflow

1. Build the application in the applications repo
   (`applications/<app>/build.sh`, freestanding
   `x86_64-unknown-none`; `PURPLE_OS_ROOT` may point at this repo for
   the linker script and packer).
2. The OS packaging flow (Creator-signed trust policy +
   AegisDetect) stages the resulting `.apapplication` bundle into
   `build/applications/` via `scripts/purpleos-aegis64` /
   `scripts/sign_and_stage_apps.sh`. (VLC is GPL software and is
   deliberately **not** shipped or preinstalled in the OS image —
   see the VLC note under Reproducibility limitations.)
3. The signed system image is built from staged artifacts only;
   application source is never required at image-build time beyond
   step 1's optional rebuild.

## Reproducibility limitations (honest)

- Firefox/Gecko does **not** build end-to-end (FreeType font-list
  wall; see the applications repo `applications/firefox/README.md`
  and `AI_RESUME.md`). `purple_std_probe` additionally requires the
  Gecko vendor tree (`firefox-135.0`) from the Gecko build checkout.
- VLC upstream 32×32 XPM logo asset was absent in both repositories
  at migration time; a transparent placeholder is vendored and
  clearly identified in `applications/vlc/vlc-app/src/logo.rs`.
- Untracked Gecko/sysroot working copies (`gecko-src/`,
  `sdk/aegis64-sysroot/src/`) are build inputs retained locally;
  they are not canonical source and are not committed anywhere.

## Duplicate trees

Removed 2026-12-13 (working tree; commit only on separate
authorization): the `Apps Sources/` application trees, the
`Apps Source` symlink, `sdk/gecko/`, `sdk/purple_gecko_shim/`,
`sdk/purple_gecko_vendor/`, `sdk/purple_std_probe/`, and tracked
`sdk/aegis64-sysroot/` scripts/headers. Equivalence was verified
before removal (applications-repo copies are the adapted canonical
versions: `app.toml` manifests, workspace deps, `SDK/` paths; Gecko
patch series identical including 0027–0031).
