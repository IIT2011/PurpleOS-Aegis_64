# Patches & Divergences

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

## Official Firefox 162.0 Gecko Tree (`gecko-src/firefox/`)
Applied by `sdk/gecko/apply-patches.sh`; patch sources live in
`sdk/gecko/patches/`.

1. **`0001-mozinfo-android-host.patch`** — `testing/mozbase/mozinfo/mozinfo/mozinfo.py`
   treats `platform.system() == "Android"` (Termux host) as Linux, and the
   `prctl` seccomp probe falls back from `libc.so.6` to `libc.so` and to a
   no-sandbox result when no libc can be loaded. Without this, every `mach`
   command fails while importing `mozinfo`.
2. **`0002-configure-aegis64-target.patch`** — `build/moz.configure/init.configure`
   maps raw OS `aegis64` to the GNU userland / Linux kernel class. The raw OS is
   preserved so the Rust lookup can identify the custom target.
3. **`0003-rust-aegis64-target.patch`** — `build/moz.configure/rust.configure`
   returns `x86_64-aegis64` when rustc has no built-in candidate (custom JSON
   targets are absent from `rustc --print target-list`), and skips the
   standalone `rustc --target` std probe because the Aegis64 std is built with
   `-Zbuild-std` and is not installed in the rustup sysroot.
4. **`0004-config-sub-aegis64.patch`** — `build/autoconf/config.sub` accepts
   `aegis64` as a basic OS and canonicalizes `x86_64-aegis64` to
   `x86_64-pc-aegis64`.
5. **`0005-compiler-target-aegis64-kernel.patch`** — the compiler kernel probe
   treats `__aegis64__` as Linux-class. The Clang wrappers define
   `-D__aegis64__=1` while targeting LLVM's `x86_64-unknown-linux-gnu`; the
   bare-metal `none` target is unusable because Clang maps its linker to
   `false`. (Wrappers pass foreign `--target` values such as `wasm32-wasi`
   through untouched so the WASI kernel probe is not poisoned.)
6. **`0006-configure-static-libcxx-aegis64.patch`** — skips Gecko's
   NEEDED-based static-libstdc++ detection when `AEGIS64_SYSROOT` is set:
   Aegis64 has no dynamic loader, so static libc++ is required, not an error.
7. **`0007-toolkit-midir-aegis64.patch`** — WebMIDI/midir is unsupported on
   Aegis64 (it would pull in ALSA via pkg-config); audio uses the OSS cubeb
   backend via `--enable-audio-backends=oss`.
8. **`0008-toolkit-headless-aegis64.patch`** — offers a `cairo-aegis64`
   toolkit choice for aegis64 targets (selected in the mozconfig). Aegis64
   has no GTK stack; the dedicated `widget/aegis64` backend (below) is
   built on the headless widget classes until a native Purple widget
   backend supersedes them.
9. **`0009-widget-aegis64-dir.patch`** — builds `widget/aegis64` for the
   aegis64 toolkit. The backend sources themselves are an overlay, not a
   patch: `sdk/gecko/widget-aegis64/` (`nsAppShell` poll()/wake-pipe loop,
   `nsWidgetFactory` with headless clipboard/sound/top-level windows,
   `components.conf`) is copied into the tree by `apply-patches.sh`.
10. **`0010-rust-build-std-aegis64.patch`** — passes
    `-Zbuild-std=std,panic_abort` to cargo for aegis64 targets (as for
    TSan): there is no installed std for `x86_64-pc-aegis64`. The target
    spec is provided under both names in `sdk/gecko/target/`; `build.sh`
    sets `RUSTC_BOOTSTRAP=1`, `RUSTFLAGS=-Zunstable-options`, and a
    canonical `__CARGO_TESTS_ONLY_SRC_ROOT` pointing at
    `../rust-std-aegis64/library`. `sdk/gecko/vendor-std-deps.py` aligns
    Gecko's vendored crates with the std lock (in-place upgrades for
    cfg-if/libc/memchr/rustc-demangle; multi-version directory-source
    entries for object/gimli/find-msvc-tools/miniz_oxide; adds addr2line).

11. **`0011-getrandom-aegis64-backend.patch`** — vendored getrandom gets
    an aegis64 backend issuing syscall 318 directly (vendored libc has
    no aegis64 items). *Now inert:* since the target spec declares
    `os="linux"` (see `sdk/gecko/target/*.json`), the upstream Linux
    backend is selected instead. Kept for provenance; checksums updated.
12. **`0012-url-aegis64-file-paths.patch`** — `Url::from_file_path` etc.
    were `cfg(unix)`-gated (false for aegis64); added aegis64 to the
    gates with `OsStr::as_encoded_bytes` fallbacks. *Now inert* under
    `os="linux"` (unix gates pass natively). Kept; checksums updated.

    (Numbers 0013/0014 were used same-session for libc/glean patches
    that were reverted once the linux/musl target-spec route made them
    unnecessary; the gap is intentional. Also note for `0010`:
    `RUSTFLAGS` is captured at configure time, so it now also lives in
    `mozconfig.aegis64.in`; the vendor script subsequently gained
    rand/rand_core 0.9 multi-version entries and std-only crates
    wasip1/2/3, wit-bindgen, dlmalloc, hermit-abi, moto-rt,
    r-efi(-alloc), unwinding, vex-sdk, getopts, rustc-literal-escaper,
    rand_xorshift, fortanix-sgx-abi — lock spelling has no second 'r'.)

15. **`0015-gamepad-aegis64-fallback.patch`** — `dom/gamepad` Linux
    backend needs glib/gio; route the aegis64 toolkit to the fallback
    backend (no gamepads) like other non-Linux toolkits.
16. **`0016-dom-aegis64-fallbacks.patch`** — WebGPU DMABuf shared
    textures excluded on aegis64 (no DMABufDevice export outside
    gtk/wayland; `SharedTexture.cpp`/`CanvasContext.cpp` guards widened
    with `!MOZ_WIDGET_AEGIS64`); WebSerial Posix service excluded
    (needs gio), falling back to `TestSerialPlatformService` via a
    widened condition in `SerialPlatformService.cpp`.
17. **`0017-webgpu-dmabuf-stubs-aegis64.patch`** — `WebGPUParent.cpp`
    DMABuf FFI callbacks (`wgpu_server_get_dma_buf_fd/info`,
    `..._dmabuf_modifiers`) stubbed to failure returns on aegis64;
    Rust declares them under `cfg(target_os = "linux")` and handles
    failure gracefully.
18. **`0018-cairo-no-pdf-aegis64.patch`** — cairo PDF sources are built
    for every non-cocoa toolkit but `CAIRO_HAS_PDF_SURFACE` needs
    `MOZ_PDF_PRINTING` (windows/gtk/android only); exclude aegis64
    like cocoa/uikit until PDF printing has a backend.
19. **`0019-gfx-aegis64-platform.patch`** — new minimal
    `gfxAegis64Platform` (FT2 font list, offscreen image surfaces,
    software vsync, no acceleration), thebes `moz.build` branch,
    `gfxPlatform.cpp` dispatch (`MOZ_WIDGET_AEGIS64`), and FT2
    enumeration of `/fonts`, `/usr/share/fonts`, `/system/fonts`
    (bundled omnijar fonts also apply).
20. **`0020-widget-aegis64-ipdl.patch`** — generic stub
    `PCompositorWidget.ipdl` gains `NotifyClientSizeChanged` +
    `CleanupResources` (mirroring gtk), which
    `HeadlessCompositorWidgetParent` overrides unconditionally.
21. **`0021-gfx-tree-freetype-aegis64.patch`** — in-tree FreeType
    enabled for aegis64 at configure level (`tree_freetype` in
    `toolkit/moz.configure`, as for Android; no system freetype/
    fontconfig), plus `aegis64` added to the `MOZ_ENABLE_FREETYPE` /
    `CAIRO_FT_CFLAGS` toolkit tuples in thebes, 2d,
    webrender_bindings and skia.
22. **`0022-gfx-ft-exports-aegis64.patch`** — remaining FT gates:
    `UnscaledFontFreeType` export/sources in gfx/2d and the skia FT
    block in `generate_mozbuild.py`.
23. **`0023-ft2fontlist-aegis64-guards.patch`** — `gfxFT2FontList.cpp`
    was Android-only (unconditional `<android/log.h>`,
    `gfxAndroidPlatform.h`, Android standard-fonts arrays). Guards
    widened to Android; aegis64 uses `StandardFonts-linux.inc` lists
    in the constructor, `GetVisibilityForFamily` and
    `GetFilteredPlatformFontLists`.
24. **`0024-gfx-ft-factory-aegis64.patch`** — `Factory::
    CreateScaledFontForFreeTypeFont` declaration/definition widened
    from `MOZ_WIDGET_ANDROID` to aegis64, and `MOZ_ENABLE_FREETYPE`
    auto-defined in `2D.h` for aegis64.
25. **`0025-gfx-scaledfont-ft-aegis64.patch`** — `ScaledFontFreeType`
    include in `Factory.cpp` and its sources in gfx/2d `moz.build`
    widened to aegis64.
26. **`0026-staticprefs-ft-aegis64.patch`** — `gfx.font_rendering.
    freetype.gamma/.enhanced_contrast` StaticPrefs (GTK/Android-gated
    in `StaticPrefList.yaml`) also defined for aegis64;
    `ScaledFontFreeType` reads them unconditionally.
27. **`0027-cargo-host-linker-termux-loader.patch`** — host-only:
    on Termux (aarch64) build hosts, cargo host links pass
    `--dynamic-linker,/lib/ld-linux-aarch64.so.1` when that loader
    exists. Rustup's `aarch64-unknown-linux-gnu` std objects have
    PT_TLS alignment 8, which bionic's `/system/bin/linker64`
    rejects at exec time; Termux's loader (the interp plain cargo
    links get) tolerates it. Inert on other hosts. (Related Termux
    host fixes, outside the tree: `libgcc_s.a` in the Termux prefix
    is a real archive — copy of `libunwind.a` plus `bcmp`,
    `__errno_location`, `__xpg_strerror_r` shims — because rustup
    host links pass `-lgcc_s`, which Termux does not ship; and the
    Arch Linux ARM proot rootfs needs `pacman -S llvm clang-libs
    clang` for a glibc libclang/clang pair. The HOST_CC=glibc-cc
    selection lives in `build.sh`/`probe-configure.sh`, which append
    `HOST_CC`/`HOST_CXX`/`LIBCLANG_PATH` exports and
    `--with-libclang-path=/usr/lib` to the generated mozconfig on
    aarch64-linux-gnu-cc hosts only.)
28. **`0028-mozsystemmonitor-timestamps.patch`** — host tooling:
    `BaseResourceMonitor` early-returns when psutil is missing or
    its probes fail (proot denies `/sys/block`, `/proc/net/dev`)
    without setting `start_timestamp`/`_pipe`/`_running`, crashing
    mach in `_build_meta()`/`_drain_pipe()`. Hoists default init
    above the early returns, widens the disk/net counter helpers
    to fall back to `PsutilStub` on any exception, and makes
    `start_streaming` a no-op in degraded mode.
29. **`0029-rustmk-libclang-path.patch`** — build plumbing:
    `RUN_CARGO_ACTION` now prefixes the cargo recipe env with
    `LIBCLANG_PATH=$(MOZ_LIBCLANG_PATH)` and `CLANG_PATH`
    (preferring a system `/usr/bin/clang` when present, else
    `MOZ_CLANG_PATH`). Configure-detected libclang/clang were
    previously never forwarded to cargo build scripts, which fell
    back to clang-sys default search (on Termux: bionic libclang
    that cannot dlopen into glibc host tools, plus mismatched
    headers). Inert where detection already matches the default
    search (Arch x86_64).
30. **`0030-rust-debuginfo0-codegen16.patch`** — host RAM:
    `rust_compile_flags` emits `debuginfo=0` (was 2) and
    `MOZ_RUSTFLAGS_CODEGEN` is `-C codegen-units=16` (was 1).
    Upstream defaults made single crates (`firefox-on-glean`)
    peak past the 11 GiB RAM of the Termux build host (rustc
    SIGKILLed). Build command on this host:
    `CARGO_BUILD_JOBS=1 sdk/gecko/build.sh -j2`. (Adding swap is
    impossible: `swapon` is unimplemented under proot.)
31. **`0031-pcontent-fontlist-entry-aegis64.patch`** — IPDL:
    `SystemFontListEntry`'s 8-field Android variant now also
    selected by `MOZ_WIDGET_AEGIS64`. `gfxFT2FontList` (enabled
    by 0022–0026) constructs/reads faceName/filepath/index/range
    fields that the 2-field Linux pattern variant lacks
    (`no member named 'faceName'` ×20 at first compile). IPDL
    `#if` guards survive into generated C++, where
    `MOZ_WIDGET_AEGIS64` is defined via `mozilla-config.h`.
    Single-process build, so the entry never crosses processes.
    *Applied; FT2 recompile not yet verified (build frozen
    2026-12-13 by user request before the checkpoint).*

Non-patch port fixes (2026-12-12/13 Termux sessions, in-tree):
toolchain wrappers (`sdk/gecko/toolchain/aegis64-clang{,++}`) now
treat `x86_64-*-linux-musl/gnu` `--target` values (as emitted by
cc-rs for our linux/musl spec) as aegis64 targets instead of
foreign pass-through — previously swgl's cc-rs compile lost the
sysroot and pulled host glibc headers. `build.sh`/
`probe-configure.sh` append `HOST_CC=cc`/`HOST_CXX=c++`/
`LIBCLANG_PATH=/usr/lib` + `--with-libclang-path=/usr/lib` to the
generated mozconfig when `cc -dumpmachine` is
`*aarch64*linux-gnu*` (see 0027/0029 notes).

Overlay fixes (not patches, in `sdk/gecko/widget-aegis64/`): `moz.build`
gained `XPCOM_MANIFESTS += ["components.conf"]` (without it GfxInfo/
appshell were never registered) and `components.conf` sound/clipboard
entries gained `'type'` (generator rejects factory-only entries
defaulting to `nsISupports`).

Host-only build ergonomics: the Gecko tree lives at `gecko-src/firefox/`
(no spaces), because `mach` rejects checkout paths containing spaces.
(The former `To be Ported Natively/firefox` 164.0a1 tree was deleted;
the 162.0 tree is re-extracted from the official tarball as needed.)

## Rust `std` Fork (`../rust-std-aegis64/library/std/`)
Isolated to `target_os = "aegis64"` `cfg_select!` arms and `aegis64.rs` platform modules:
- `src/sys/pal/aegis64/{mod.rs, common.rs, syscall.rs}`: syscall ABI wrappers and `init_main_tls()`
- `src/sys/alloc/aegis64.rs`: 64 KiB chunked allocator over `SYS_ALLOC`/`SYS_FREE`
- `src/sys/env/{mod.rs, aegis64.rs}`: process-local environment store
- `src/sys/fs/{mod.rs, aegis64.rs}`: PurpleFS/VFS file and `SYS_GETDENTS64` directory operations
- `src/sys/net/connection/{mod.rs, aegis64.rs}`: socket syscalls (`SYS_SOCKET`, `SYS_BIND`, `SYS_LISTEN`, `SYS_ACCEPT`, `SYS_CONNECT`, `SYS_GETSOCKNAME`, `SYS_GETPEERNAME`) + `LookupHost` via `SYS_DNS_RESOLVE (0x111d)`
- `src/sys/paths/{mod.rs, aegis64.rs}`: `getcwd`/`chdir`/`temp_dir`/`home_dir`
- `src/sys/pipe/{mod.rs, aegis64.rs}`: `Pipe` over `SYS_PIPE2 (293)` with `EAGAIN` yield-retry
- `src/sys/process/{mod.rs, aegis64.rs}`: `Command`, `Process`, `ExitStatus`, `getpid()` over `SYS_SPAWN_APP (0x111c)`, `SYS_WAIT4 (61)`, `SYS_KILL (62)`, `SYS_GETPID (39)`
- `src/sys/stdio/{mod.rs, aegis64.rs}`: `Stdin`, `Stdout`, `Stderr`
- `src/sys/thread/{mod.rs, aegis64.rs}`: `SYS_CLONE` + `SYS_FUTEX` thread spawning and joining
- `src/sys/thread_local/{mod.rs, key/aegis64.rs}`: `IA32_FS_BASE` `ThreadTlsBlock` (`fs:[0]`)
- `src/sys/time/{mod.rs, aegis64.rs}`: `CLOCK_MONOTONIC` / `CLOCK_REALTIME`

## Kernel Additions (`src/kernel/`)
- `src/kernel/task.rs`: `owns_cr3`, `fs_base`, `clear_child_tid`, `spawn_user_thread()`, `install_user_task_with_parent()`, `reap_native()` parent-alive guard, `set_current_fs_base()`, `get_ticks()`; `reclaim_task_at(SchedState, idx)` reaps in place and destroys a PML4 only when no other live task shares its `cr3`.
- `src/kernel/posix.rs`: futex waiters carry `cr3` and `FUTEX_WAKE` is address-space-scoped; an unwoken wait returns `-ETIMEDOUT`; `posix_write()` drops `OPEN_FILE_TABLE` before blocking pipe/socket writes; `retain_fd_table_refs()`, `posix_listen`/`posix_accept`/`posix_getsockname`/`posix_getpeername`, and scheduler-tick `posix_clock_gettime()`.
- `src/kernel/switch.s`: preserve `IA32_FS_BASE` across `%fs` selector load in `enter_user_mode`.
- `src/kernel/syscall.rs`: `SYS_ACCEPT (43)`, `SYS_LISTEN (50)`, `SYS_GETSOCKNAME (51)`, `SYS_GETPEERNAME (52)`, `SYS_CLONE (56)`, `SYS_ARCH_PRCTL (158)`, dispatch range expanded to `SYS_HTTPS_ROOTS (0x111e)`.
- `src/net/socket.rs` & `src/net/https_roots.rs`: loopback `127.0.0.1` `listen`, `accept`, `local_addr`, `peer_addr`, peer-to-peer `send`/`recv`/`close`, and `bundle_len()`/`copy_bundle()`; `close()` clears peer back-references and pending-accept children.
- `src/kernel/app_runtime.rs` & `src/kernel/apexec.rs`: shared-CR3 `native_heap` scanning, `launch_with_parent()`, `SYS_SPAWN_APP (0x111c)`, `SYS_DNS_RESOLVE (0x111d)`, `SYS_HTTPS_ROOTS (0x111e)`.

## Upstream Firefox Compatibility Bridges (`sdk/purple_gecko_vendor/`)
- `sdk/purple_gecko_vendor/derive_more_099/`: `0.99.999` -> `1.0.0-beta.2` Pure-Rust bridge for `selectors v0.26.0`
- `sdk/purple_gecko_vendor/time_01/`: `time 0.1.45` `precise_time_ns()` Pure-Rust shim over `std::time::Instant` for `webrender_api v0.62.0`

## Native Firefox Application (`Apps Sources/firefox/`)
- Renamed from `Apps Sources/purple-gecko-browser/`; crate/package `firefox` `v0.2.0`.
- New platform/engine modules authored for Purple OS (MPL-2.0): `firefox_ui.rs`, `about_pages.rs`, `real_engine.rs`, `wr.rs`, `css_engine.rs`, `js_engine.rs`, `extensions.rs`, `necko_h2.rs`, `necko_services.rs`, `themes.rs`, `tls13.rs`, `net_http.rs`, `html_render.rs`, `nserror.rs`.
- **Dependency model changed:** the crate now resolves `app_units`, `base64`, `cssparser 0.34`, `encoding_rs`, `flate2`, `precomputed-hash`, `selectors 0.26`, `sha2`, `ttf-parser`, `unicode-bidi`, `url`, and `xml-rs` from crates.io. The unmatchable `webrender_api 0.62.0` path dependency is replaced by `src/wr.rs`, a local display-list compatibility stub.
- **CSS parser adjustment:** `css_engine.rs` was updated for `cssparser 0.34` (`BasicParseError::unexpected_token()` → `Parser::new_unexpected_token_error(tok)`, two-lifetime `Parser<'i, 't>`, `ParserInput`, and `SelectorImpl`/`NonTSPseudoClass`/`PseudoElement` associated types).
- **Real rendering path:** `real_engine.rs` implements html5ever parsing, a CSS cascade, taffy layout, tiny-skia rasterization, ab_glyph text, external stylesheet inlining (max four), scrolling, and link hit testing.
- Build script (`build.sh`) emits `firefox.elf` and signs `purple.gecko.apapplication` when the publisher key exists; it no longer requires the upstream Gecko tree.
- `scripts/purpleos-aegis64` now builds/signs all apps from an `app_specs` table and regenerates a unified `trust.policy` before signing `cmd.dtbase` and APDRVs.
