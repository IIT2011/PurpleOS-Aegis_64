# AI Resume — Firefox 162.0 (Gecko) port to PurpleOS/Aegis64

Last updated: 2026-12-12. **Build is stopped** (user request). Resume below.

## Objective

Port official Firefox **162.0** (Gecko, C/C++) to Aegis64 with minimal
platform-glue changes, keeping the existing pure-Rust browser
(`Apps Sources/firefox/`) working as fallback. Plan/gates:
`docs/firefox_rustification/GECKO_PORT_PLAN.md`. Status:
`docs/firefox_rustification/BUILD_STATUS.md`. Patches:
`docs/firefox_rustification/PATCHES.md`.

## Git state

- Branch `Aegis_Purple`, synced with `origin/Aegis_Purple` at `03b4eda8`.
  **Nothing committed.** All port work is uncommitted:
  - Tracked modifications vs last push: **19 files, +985 / −405**
    (`git diff HEAD --stat`).
  - New untracked files: **34 files, 3153 lines** (`git ls-files
    --others --exclude-standard`): `sdk/gecko/**`, `sdk/aegis64-sysroot/**`
    (scripts/headers only), `docs/.../GECKO_PORT_PLAN.md`,
    `Apps Sources/firefox/src/{real_engine,wr}.rs`.
  - Not counted (gitignored): `gecko-src/` (Firefox 162.0 tree, ~4.9 GiB),
    sysroot build outputs, objdir. The tree is regenerated from the
    official tarball + `sdk/gecko/patches/*.patch` + overlays below.

## Environment quirks (important)

- Host: Termux/Android aarch64 in proot; clang 21.1.8 (Android triple),
  rustc 1.100.1, cmake/ninja/nasm/node present. `cbindgen` installed via
  `cargo install cbindgen --locked` → `~/.cargo/bin/cbindgen`, symlinked
  to `/usr/sbin/cbindgen`.
- **The server restarts frequently and kills background builds.** Objdir
  on disk persists; just rerun the build (incremental). Each resume costs
  ~4 min backend regeneration because mach sees PID/env changes.
- Do **not** edit `sdk/gecko/build.sh` while a build it launched is
  running — bash reads scripts incrementally and can corrupt execution.
- Gecko tree must stay at a path without spaces: `gecko-src/firefox/`.
- mach detects "AI agent" and truncates terminal output. Full log:
  `gecko-src/firefox/obj-x86_64-pc-aegis64/.mozbuild/logs/build/build_log_*.log`
  (newest). Grep that file for `error:`; ignore the huge
  `D Environment:` dump lines.

## Done (verified)

1. **Sysroot (Gates G2/G3 complete)** — `sdk/aegis64-sysroot/`:
   - `build-musl.sh`: musl 1.2.5 (SHA-256 `a9a118bb…e4`) static **PIC**
     `libc.a` + CRT, flat sysroot + `usr/{include,lib}` symlinks, minimal
     `headers/linux/{futex,random}.h`. PIC is required or Gecko's
     shared-object configure probes fail.
   - `build-runtimes.sh`: LLVM 21.1.8 compiler-rt builtins + libunwind +
     libc++abi + libc++ (musl mode, static) vs the musl sysroot, plus
     driver aliases `libgcc.a` (builtins), `libgcc_eh.a`/`libgcc_s.a`
     (libunwind), `libc++_shared.a`/`libstdc++.a` (merged archive — this
     clang driver always asks for `-lc++_shared`).
   - Verified: C and C++ (iostream, exceptions, RTTI) hello programs link
     through `sdk/gecko/toolchain/aegis64-clang{,++}` to static x86-64
     `ET_EXEC`, no dynamic section. Wrapper passes foreign `--target`
     (e.g. wasm32-wasi probes) through untouched.
2. **Configure passes (exit 0)** — `sdk/gecko/probe-configure.sh`,
   mozconfig template `sdk/gecko/mozconfig.aegis64.in` (headless-based
   `cairo-aegis64` toolkit, OSS audio, `--disable-jit`, no
   wasm-sandboxed-libs, `--disable-necko-wifi`). Patches `0001`–`0010`
   in `sdk/gecko/patches/` (see `PATCHES.md`).
3. **Rust std for target** — patch `0010` adds `-Zbuild-std=std,panic_abort`
   for aegis64. Spec JSON exists as both `sdk/gecko/target/x86_64-aegis64.json`
   and `x86_64-pc-aegis64.json`. `build.sh` sets `RUSTC_BOOTSTRAP=1`,
   `RUSTFLAGS=-Zunstable-options`, canonical
   `__CARGO_TESTS_ONLY_SRC_ROOT=<...>/rust-std-aegis64/library`
   (**must be canonical — a `..` path fails workspace matching**).
   `sdk/gecko/vendor-std-deps.py` aligns Gecko's vendored crates with the
   std lock: in-place upgrades (cfg-if 1.0.4, libc 0.2.189, memchr 2.8.3,
   rustc-demangle 0.1.28) and **multi-version directory-source entries**
   (plain dir = Gecko version, suffixed dir = std version) for
   object 0.36.4/0.39.1, gimli 0.32.3/0.34.0, find-msvc-tools
   0.1.12/0.1.11, miniz_oxide 0.8.9/0.9.1; adds addr2line 0.27.1.
4. **Widget backend overlay** — `sdk/gecko/widget-aegis64/` copied into
   the tree by `apply-patches.sh`: `nsAppShell` (poll + wake pipe,
   `nsBaseAppShell` contract), `nsWidgetFactory` (headless
   clipboard/sound, top-level/child windows = `HeadlessWidget`),
   `components.conf`, `moz.build`. Patch `0009` adds the dir to
   `widget/moz.build`.
5. **Kernel ABI v2 + packer** (not yet compile/runtime tested):
   - `scripts/package_gui_app.py --linux-abi`: allows PT_TLS (template
     stays in PT_LOAD; phdr table preserved in first load), stores
     `AT_PHDR` addr + phnum in APEX header reserved slots.
   - `src/kernel/apexec.rs`: `Image { abi, phdr, phnum }`, parser accepts
     abi 1/2.
   - `src/kernel/app_runtime.rs`: `linux_initial_stack()` builds
     argc/argv/envp/auxv (PHDR/PHENT/PHNUM/PAGESZ/ENTRY/RANDOM/EXECFN…)
     in the top stack page for abi 2; abi 1 path unchanged.
6. **Build progress**: `mach build -j4` passed configure, backend
   generation, and the cbindgen-metadata cargo resolution; was compiling
   generated stubs with **zero errors** when stopped. Resume command
   below; expect widget-backend compile/link errors next, then libxul.

## Resume commands

```sh
cd /data/data/com.termux/files/home/PurpleOS-Aegis_64
# (only if sysroot missing) sdk/aegis64-sysroot/build-musl.sh
# (only if sysroot missing) sdk/aegis64-sysroot/build-runtimes.sh
timeout 28800 sdk/gecko/build.sh -j4 > /tmp/opencode/gecko-build.log 2>&1 &
# monitor:
L=$(ls -t gecko-src/firefox/obj-x86_64-pc-aegis64/.mozbuild/logs/build/build_log_*.log | head -1)
grep -v 'D Environment' $L | tail -3; grep -m5 -n 'error' $L
```

Configure-only check: `sdk/gecko/probe-configure.sh`.

## Next steps (ordered)

1. **Finish `mach build`** — fix errors as they surface. Most likely
   first: `widget/aegis64` compile errors (includes/`nsAppShellSingleton.h`
   expectations, `ScreenManager` helper, `GfxInfoBase` registration) and
   libxul undefined symbols (missing components.conf contracts:
   dragservice, filepicker/colorpicker, printing — stub or omit as
   needed; see `widget/gtk/components.conf` for the full list).
2. **musl crt1 PIC fix (staged, not yet rebuilt)** — `build-musl.sh`
   already appends `-fno-pic -fno-pie` for `obj/crt/crt1.o` (a PIC crt1
   breaks high-base links via `_DYNAMIC`). Run `build-musl.sh` once
   before final packaging; verify:
   `aegis64-clang++ hello.cpp -static -no-pie -Wl,--image-base=0x10000000000`.
3. **Final link must be high-base ET_EXEC**: segments ≥ `2^39`
   (`USER_MIN` in `src/kernel/apexec.rs`), entry inside an exec segment,
   ≤16 loads, ≤64 MiB pages — enforced by `package_gui_app.py`.
   Firefox links via mozbuild; adjust with `LDFLAGS=--image-base=…` in
   the mozconfig if needed. Static-pie is rejected by the packer today.
4. **Package**: `scripts/package_gui_app.py pack … --linux-abi
   --stack 1048576` (max stack 1 MiB). Needs `keys/gecko_publisher.pem`
   (absent — generate or obtain; packaging is skipped without it in
   the Rust fallback's `build.sh`).
5. **Kernel**: compile-check the ABI v2 edits (not yet compiled since
   editing — only syntax-reviewed), build kernel image, QEMU-test with a
   packed musl hello (`--linux-abi`) before testing Firefox. Fallback
   check: `Apps Sources/firefox/build.sh` must still produce
   `firefox.elf` (abi 1 path untouched).
6. **Runtime audit when Gecko runs**: musl startup tolerated ENOSYS
   calls (`set_tid_address`, `rseq`, `prlimit64` — kernel returns
   `-ENOSYS` by default). Verify `clone`
   (`src/kernel/syscall.rs` SYS_CLONE requires VM|THREAD;
   `spawn_user_thread` arg order vs musl), `arch_prctl` SET_FS ✓,
   `getrandom` ✓, `uname` ✓. Missing: `epoll_*` (NSPR uses `poll()`),
   `madvise` (mallocng tolerates failure), signals beyond stubs.
7. **Native Purple widget** (later gate): replace `HeadlessWidget`
   top-level windows with a Purple surface widget presenting the
   compositor output to the Aegis64 framebuffer; feed input events into
   `nsAppShell::ProcessNextNativeEvent`'s poll set.

## Key files

| Area | Files |
|---|---|
| Sysroot build | `sdk/aegis64-sysroot/{build-musl.sh,build-runtimes.sh,headers/linux/*.h}` |
| Gecko patches | `sdk/gecko/patches/0001..0010*.patch`, applied by `sdk/gecko/apply-patches.sh` (also overlays widget backend) |
| Toolchain wrappers | `sdk/gecko/toolchain/aegis64-clang{,++}` (target rewrite, `__aegis64__`, sysroot autodetect, `-stdlib=libc++ -nostdinc++` once headers exist) |
| Mozconfig | `sdk/gecko/mozconfig.aegis64.in` → generated `gecko-src/firefox/mozconfig.aegis64` |
| Build entry | `sdk/gecko/build.sh` (patches → vendor sync → `mach build`); configure-only: `sdk/gecko/probe-configure.sh` |
| Vendor alignment | `sdk/gecko/vendor-std-deps.py` (edits tree's `third_party/rust/` + `Cargo.lock`; idempotent) |
| Widget overlay | `sdk/gecko/widget-aegis64/*` → `gecko-src/firefox/widget/aegis64/` |
| Kernel ABI v2 | `src/kernel/apexec.rs`, `src/kernel/app_runtime.rs` (`linux_initial_stack`), packer `scripts/package_gui_app.py` |
| Fallback browser | `Apps Sources/firefox/` (do not break) |
| Docs | `docs/firefox_rustification/{GECKO_PORT_PLAN,BUILD_STATUS,PATCHES,TEST_RESULTS}.md` |
