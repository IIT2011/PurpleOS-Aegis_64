# Patches & Divergences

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
- New platform/engine modules authored for Purple OS (MPL-2.0): `firefox_ui.rs`, `about_pages.rs`, `css_engine.rs`, `js_engine.rs`, `extensions.rs`, `necko_h2.rs`, `necko_services.rs`, `themes.rs`, `tls13.rs`, `net_http.rs`, `html_render.rs`, `nserror.rs`.
- Build script (`build.sh`) emits `firefox.elf` and signs `purple.gecko.apapplication`; upstream path dependencies resolve to `To be Ported Natively/firefox/`.
- `scripts/purpleos-aegis64` now builds/signs all apps from an `app_specs` table and regenerates a unified `trust.policy` before signing `cmd.dtbase` and APDRVs.
