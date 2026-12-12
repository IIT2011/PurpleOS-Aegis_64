# AI Resume — Firefox 162.0 (Gecko) port to PurpleOS/Aegis64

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
