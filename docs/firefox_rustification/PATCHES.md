# Patches & Divergences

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

Host-only build ergonomics: the Gecko tree lives at `gecko-src/firefox/`
(no spaces) and `To be Ported Natively/firefox` is a symlink to it, because
`mach` rejects checkout paths containing spaces.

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
