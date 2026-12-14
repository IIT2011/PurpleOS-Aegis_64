# AI Resume — Firefox 162.0 (Gecko) port to PurpleOS/Aegis64

> **Update 2026-12-14:** repository separation finalized and pushed in both repos — main `d067ac36` (app sources removed, scripts rewired to `$PURPLE_APPS_DIR`), applications `7751480` (VLC + Gecko SDK components consolidated). PurpleFS v4 — Locked In. Gecko build remains stopped at the FT2 wall; resume only when asked.

Last updated: 2026-12-12 (evening session, Arch host). **Build stopped by
user request; will resume in OpenCode desktop.** Objdir retained (11 GiB).

## Objective

Port official Firefox **162.0** (Gecko, C/C++) to Aegis64 with minimal
platform-glue changes, keeping the existing pure-Rust browser
(`Apps Sources/firefox/`) working as fallback. Plan/gates:
`docs/firefox_rustification/GECKO_PORT_PLAN.md`. Status:
`docs/firefox_rustification/BUILD_STATUS.md`. Patches:
`docs/firefox_rustification/PATCHES.md` (now through `0026`).

## Git state

- Branch `Aegis_Purple` at `13440474` + this session's work, **committed**
  in the same commit as this file's update (check `git log -1`).
- Committed this session: `.gitignore` (target-spec negation),
  `sdk/aegis64-sysroot/build-runtimes.sh` (merged `libc++.a`, manual
  builtins, gcc-toolchain layout), `sdk/gecko/mozconfig.aegis64.in`
  (RUSTFLAGS/RUSTC_BOOTSTRAP/BINDGEN_CFLAGS), toolchain wrappers
  (sysroot priority + `-static` default), `vendor-std-deps.py` (extended
  ADD/MULTI lists), `sdk/gecko/target/*.json`, patches `0011,0012,0015`–
  `0026` (0013/0014 gap intentional — reverted same session), widget
  overlay fixes (`XPCOM_MANIFESTS`, components.conf `type` entries),
  docs (`BUILD_STATUS`, `PATCHES`, `GECKO_PORT_PLAN`, this file).
- Deleted: `To be Ported Natively/firefox/` (stale 164.0a1, 4.1 GiB).
- Not in git: `gecko-src/firefox/` (162.0 tree, patches applied, vendor
  synced), objdir, sysroot outputs. **Do not clobber the objdir.**

## Environment (Arch host, not Termux)

```sh
export PATH="$HOME/.local/bin:$HOME/.local/toolchain/node/bin:$HOME/.local/toolchain/nasm/bin:$HOME/.cargo/bin:$PATH"
```
clang 23.1.5 + GCC 16, rustc 1.100.1, python 3.14, 16 cores/15 GiB.
No sudo; tools are user-local (cmake/ninja pip, node 22.24, nasm 2.16.03,
cbindgen, `unzip`→`bsdunzip`).

**Server/tool daemon restarts frequently and kills foreground calls and
wipes `/tmp`.** Detached builds (`setsid nohup … &`) usually survive
tool-call interruptions but not host reboots. Poll with short calls
(`sleep 45` max); `pgrep -af 'mach build'` self-matches — use
`'mach buil[d]'`. Real log (mach truncates terminal output):
`gecko-src/firefox/obj-x86_64-pc-aegis64/.mozbuild/logs/build/build_log_*.log`
(newest); `grep -nv 'D Environment' $L | tail -3`, `grep -n ' E ' $L | grep -v TPW`.

## Pivotal decision: Rust target spec is linux/musl

`sdk/gecko/target/x86_64-{pc-,}aegis64.json`: `"os": "linux"`,
`"env": "musl"`, `"target-family": ["unix"]`, crt-static + thread-local
flags; triple name stays `x86_64-pc-aegis64`. With `os="aegis64"` there
is no `target_family` cfg and every `cfg(unix)` consumer broke. The
pure-Rust fallback keeps root `x86_64-aegis64.json` (`os=aegis64` + PAL).
Patches 0011/0012 are inert under linux/musl (kept). After changing
RUSTFLAGS/spec: delete `objdir/.rustc_info.json` (stale cfg poison) and,
for spec changes, `objdir/x86_64-pc-aegis64/`.

## Build status (stopped 2026-12-12 evening)

`./mach build` (via `sdk/gecko/build.sh -j4`) has passed: configure
(exit 0), sysroot, bindgen, full Rust resolution + std/libc/getrandom/
url/rkv/glean compile, NSPR/NSS/SpiderMonkey compile, most of `dom/`,
`gfx/cairo`, `gfx/layers`. gkrust (mono-crate) compiles but takes
~8 min alone — restarts during it lose that crate's work only.

**Not yet verified:** patches 0023–0026 were applied right before the
stop; the last invocation was recompiling `dom/` (triggered by the
`2D.h` define change) and died by user stop at `dom/file/ipc`, before
reaching `gfx/thebes` again. So the FT2 fixes are on paper only.
Expected next walls, in order: thebes FT2 compile (0022–0026),
`widget/aegis64` compile, `widget/headless` child-side linking,
libxul link, firefox exe link (needs high-base `--image-base`, see below).

Fixes already landed (see PATCHES.md 0015–0026): gamepad fallback,
WebGPU DMABuf exclusion + FFI stubs, WebSerial fallback, cairo PDF
exclusion, generic-IPDL messages, minimal `gfxAegis64Platform`
(FT2, dir-scanned fonts, software vsync), widget XPCOM manifest
registration + `type` entries, in-tree FreeType enablement and all its
gates (exports, `ScaledFontFreeType`, factory, StaticPrefs).

Pattern to reuse: most remaining walls are `MOZ_WIDGET_ANDROID`/
`MOZ_WIDGET_GTK`/`OS_TARGET == "Linux"` gates — widen with
`MOZ_WIDGET_AEGIS64` (defined in `mozilla-config.h`) or the toolkit
tuple, one numbered patch per topic, checksums updated for vendored
crates. moz.build lists must stay **sorted** (StrictOrderingOnAppendList).

## Resume commands

```sh
cd /home/saptanshu-ganguly/PurpleOS-Aegis_64
export PATH="$HOME/.local/bin:$HOME/.local/toolchain/node/bin:$HOME/.local/toolchain/nasm/bin:$HOME/.cargo/bin:$PATH"
setsid nohup timeout 28800 sdk/gecko/build.sh -j4 > "$PWD/gecko-build-bg.log" 2>&1 < /dev/null &
# poll (short calls): mach pid = pgrep -af 'mach buil[d]'
L=$(ls -t gecko-src/firefox/obj-x86_64-pc-aegis64/.mozbuild/logs/build/build_log_*.log | head -1)
grep -nv 'D Environment' $L | tail -3; grep -n ' E ' $L | grep -v TPW | head
```
Configure-only: `sdk/gecko/probe-configure.sh` (after mozconfig edits,
`rm -f objdir/config.cache objdir/config.status` first).

## Next steps (ordered)

1. **Finish `mach build`** — verify 0023–0026 compile (thebes FT2),
   `widget/aegis64`, then libxul link (undefined symbols likely:
   dragservice/filepicker/printing contracts not in overlay
   `components.conf` — stub or omit; compare `widget/gtk/components.conf`).
2. **High-base ET_EXEC link**: segments ≥ `2^39` (`USER_MIN`), entry in
   exec segment, ≤16 loads — mozconfig `LDFLAGS=--image-base=…` if the
   default link produces PIE/shared objects. musl `crt1.o` non-PIC fix
   already built in.
3. **Package**: `scripts/package_gui_app.py pack … --linux-abi
   --stack 1048576`; needs `keys/gecko_publisher.pem` (absent).
4. **Kernel/QEMU**: ABI v2 compile-checked ✓ (1 warning). QEMU-test a
   packed musl hello (`--linux-abi`) first; re-verify fallback
   `Apps Sources/firefox/build.sh`.
5. **Runtime audit**: ENOSYS tolerance (`set_tid_address`, `rseq`,
   `prlimit64`), `clone` (VM|THREAD), `madvise`/`epoll_*` missing OK.
6. **Native Purple widget** (later): replace HeadlessWidget top-levels
   with Purple surface widget + input into `nsAppShell` poll set.

## Post-lock-in commit — 2026-12-13 (user request)

All working-tree changes through the PurpleFS v4 lock-in were
committed and pushed at user request (limits lifted): PurpleFS
v2-hardening/v3/v4 (contract: `docs/PURPLEFS_V3_CONTRACT.md`,
lock-in verdict APPROVED (recorded at the time as "FROZEN — APPROVED"; terminology updated 2026-12-14), QEMU 24/25 on v3+v4 images,
cases #1–#31), VLC user-apps move, Gecko patches 0027–0031 +
pure-Rust fallback purge, storage flush-durability gating, and
256 KiB boot/task stacks. Gecko build remains stopped at the
FT2 wall per below; resume only when asked.

## Frozen state — 2026-12-13 (user stop; READ FIRST)

**Build is STOPPED by user request. Do not relaunch unless asked.**
State of the Gecko port at freeze time:

- **Verified complete:** configure, backend gen, bindgen, full cargo
  (`Finished release profile in 23m45s`, `libgkrust.a`), C++ through
  all of `dom/` + `gfx/cairo|layers|wr/swgl|webrender`. Zero errors
  until the FT2 wall.
- **Wall hit:** `gfx/thebes/gfxFT2FontList.o` — 20 errors
  (`no member named 'faceName'` etc. on IPDL `SystemFontListEntry`).
  Fix **patch 0031 applied in-tree** (Android-shape entry for
  `MOZ_WIDGET_AEGIS64`) but **FT2 recompile NOT verified** — runs
  27/28 died at reboots during backend regen before reaching it.
- **Objdir retained** on this Termux host
  (`gecko-src/firefox/obj-x86_64-pc-aegis64/`, ~2.1 GiB+, incremental).
  Resume (only when user asks):
  `setsid nohup env CARGO_BUILD_JOBS=1 timeout 28800 sdk/gecko/build.sh -j2 > "$PWD/gecko-build-bg.log" 2>&1 < /dev/null &`
  then poll the newest `build_log_*.log` for `gfxFT2FontList.o` result,
  then `widget/aegis64`, libxul link, firefox link.
- **Fallback purged 2026-12-13 by user decision:** `Apps Sources/firefox/`
  AND `Apps Source/firefox/` (identical copies, ~541 MiB each) deleted
  from working tree. Committed/pushed 2026-12-13 at user request. There is
  no fallback binary anymore; Gecko is the only track.
- **Uncommitted session changes:** new patches `0027`–`0031`,
  `sdk/gecko/{build.sh,probe-configure.sh,mozconfig.aegis64.in}`,
  toolchain wrappers (musl-target handling), docs
  (`PATCHES.md`, `BUILD_STATUS.md`, `GECKO_PORT_PLAN.md`, this file),
  fallback deletions above. Host-side (not in repo): pacman
  `llvm/clang-libs/clang` in proot rootfs; Termux-prefix `libgcc_s.a`
  shim archive. Server reboots frequently kill detached builds and
  poll calls; objdir survives; relaunch resumes.

## Termux host addendum (2026-12-12, later session)

This session runs on the **Termux/aarch64 proot** host (Debian
aarch64 glibc rootfs, 5 cores), NOT the Arch host above. The Arch
11 GiB objdir is not here and cannot be continued cross-host; this
host's objdir (486 MiB, aarch64 host tools) was continued instead:
re-apply patches (`build.sh` does), rm `config.cache`/`config.status`/
`.rustc_info.json`, relaunch. Cross-compilation to `x86_64-aegis64`
works from aarch64 exactly as from x86_64.

Termux-host build walls found and fixed (all in-tree now):
1. **`-lgcc_s` missing** — Termux ships no `libgcc_s`. Fix applied
   *outside* the repo: `/data/data/com.termux/files/usr/lib/libgcc_s.a`
   is now a real archive = copy of prefix `libunwind.a` + `bcmp`,
   `__errno_location`, `__xpg_strerror_r` shims (glibc symbols rustup
   linux-gnu std needs; bionic lacks them). Only matters while
   Termux clang is the host linker.
2. **Host Rust binaries abort at exec** — with Termux (bionic)
   clang as host linker, binaries get `/system/bin/linker64`
   interp (rejects PT_TLS align 8 from rustup std objects) or,
   after patch 0027's lenient-loader interp, fail on bionic
   sonames (`libc.so` vs Debian's ld script). Root cause: two
   toolchains coexist (`/usr/sbin/cc` = glibc gcc; Termux clang =
   bionic). Plain cargo works because it uses glibc `cc`.
3. **Fix in tree**: `build.sh`/`probe-configure.sh` append
   `export HOST_CC=cc` + `export HOST_CXX=c++` to the *generated*
   mozconfig when `cc -dumpmachine` is `*aarch64*linux-gnu*`
   (mach honors only top-level mozconfig exports for HOST_CC;
   `case` blocks in mozconfig are ignored, and env HOST_CC is
   scrubbed). Arch x86_64 unaffected (still clang). Patch 0027
   (cargo-host-linker lenient loader) is now mostly redundant but
   harmless; keep.
4. **Stale-artifact trap**: cargo does not fingerprint linker
   changes — after fixing the host linker, delete stale
   `release/build/*/out/build_script_build` files with
   `[libc.so]` NEEDED + their `.fingerprint` dirs, else cargo
   re-runs the old binary forever.

With those, run 10 (2026-12-12) got past `rust.mk`:
`compiler_builtins` build script executes, cargo compiling
(`proc-macro2`, `thiserror`, …). Remaining expected walls in
order: thebes FT2 (0022–0026, still unverified), `widget/aegis64`
compile, libxul undefined symbols, high-base firefox exe link.
Full `mach build` on this host = hours (5 cores, proot).

5. **bindgen libclang** — with glibc `cc` as host compiler, cargo
   build scripts (bindgen) dlopen libclang at runtime and found
   Termux's *bionic* `libclang.so` (fails: `libdl.so` bionic soname
   missing). The proot rootfs is **Arch Linux ARM**: installed
   `pacman -S llvm clang-libs clang` (glibc libclang 23.1.7 +
   clang 23). `build.sh`/`probe-configure.sh` also append
   `--with-libclang-path=/usr/lib`, and patch **0029** makes
   `rust.mk` pass `LIBCLANG_PATH=$(MOZ_LIBCLANG_PATH)` +
   `CLANG_PATH` (preferring `/usr/bin/clang`) into the cargo recipe
   env — mozconfig/mach env otherwise never reaches cargo build
   scripts. (`--with-clang-path` is rejected when the target
   compiler is clang; don't use it.) Verified: `gecko-profiler`
   bindgen build script compiles clean in run 17.
6. **mach resource-monitor crash** — patch **0028**: proot denies
   `/sys/block` + `/proc/net/dev`, so mozsystemmonitor's psutil
   probes fail and it early-returns uninitialized. Patch hoists
   defaults, widens helper fallbacks. (Jobs killed with SIGTERM
   to the `setsid` process group; cargo does not fingerprint
   linker/env changes — delete stale `build_script_build` +
   `.fingerprint` dirs after toolchain-env fixes.)

Run 17 state: past configure/backend/bindgen; cargo + C++ compiling
through the tree (objdir growing; no errors yet). Next walls:
thebes FT2 (0022–0026 unverified), `widget/aegis64`, libxul link,
high-base firefox link. Poll:
`L=$(ls -t gecko-src/firefox/obj-x86_64-pc-aegis64/.mozbuild/logs/build/build_log_*.log | head -1); grep -n ' E ' $L | grep -v TPW | tail`.

7. **RAM (aggressive)** — host has 11 GiB; `firefox-on-glean` rustc
   peaked 6.3 GB+ at upstream `debuginfo=2 codegen-units=1` and was
   SIGKILLed. Patch **0030** sets `debuginfo=0` +
   `codegen-units=16` (rust-only substs; C++ untouched). Build with
   `CARGO_BUILD_JOBS=1 … build.sh -j2`. `swapon` unavailable under
   proot (Function not implemented). Server reboots kill detached
   builds — relaunch incrementally; a reboot mid-backend-gen can
   leave `post-build step … [Errno 38]` errors that the next
   backend regen repairs.

## Key files

| Area | Files |
|---|---|
| Target specs | `sdk/gecko/target/*.json` (linux/musl/unix-family) |
| Mozconfig | `sdk/gecko/mozconfig.aegis64.in` (RUSTFLAGS, BINDGEN_CFLAGS) |
| Wrappers | `sdk/gecko/toolchain/aegis64-clang{,++}` |
| Sysroot | `sdk/aegis64-sysroot/{build-musl.sh,build-runtimes.sh}` |
| Patches | `sdk/gecko/patches/0001..0026*.patch` via `apply-patches.sh` |
| Vendor sync | `sdk/gecko/vendor-std-deps.py` (idempotent, run by build.sh) |
| Widget overlay | `sdk/gecko/widget-aegis64/*` (manifest + types fixed) |
| Gfx platform | patch 0019 (`gfxAegis64Platform.{h,cpp}` in tree) |
| Kernel ABI v2 | `src/kernel/apexec.rs`, `app_runtime.rs`, packer |
| Docs | `docs/firefox_rustification/{GECKO_PORT_PLAN,BUILD_STATUS,PATCHES}.md` |
