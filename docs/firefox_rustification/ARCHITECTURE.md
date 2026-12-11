# Firefox Rustification Architecture (`x86_64-aegis64`)

## 1. Kernel / Userspace Boundary (`Aegis_64`)
- **Process & Thread Model (`src/kernel/task.rs`, `src/kernel/switch.s`):**
  - Processes own their PML4 (`owns_cr3 = true`) and are loaded from signed `.apapplication` bundles (`apexec` + `AegisDetect`).
  - Threads spawned via `SYS_CLONE (56)` share the parent `cr3` (`owns_cr3 = false`), inherit ref-counted `OPEN_FILE_TABLE` descriptors (`retain_fd_table_refs()`), run with independent `IA32_FS_BASE` (`0xC000_0100`) restored in `schedule()` and preserved across `enter_user_mode`, and clear/wake `clear_child_tid` via `SYS_FUTEX (202)` on exit.
  - Shared-CR3 heap allocations (`SYS_ALLOC = 0x1108`, `SYS_FREE = 0x1109`) scan `native_heap` across all active tasks sharing `cr3`.
  - `reclaim_task_at(&mut SchedState, idx)` reaps a task by index and destroys its PML4 only when no other live task still references the same `cr3`, so sibling threads cannot lose their page tables during teardown.
- **Futex (`src/kernel/posix.rs`):** waiters record the caller `CR3`; `FUTEX_WAKE` matches on both `cr3` and `uaddr`, and an unwoken wait returns `-ETIMEDOUT` (`-110`). The futex word is validated under the waiter-table lock.
- **Userspace `std` PAL (`../rust-std-aegis64/library/std/src/sys/`):**
  - Target spec: `x86_64-aegis64.json` (`os = "aegis64"`, `code-model = "large"`, `relocation-model = "static"`, `panic-strategy = "abort"`).
  - Pure-Rust PAL modules: `pal/aegis64`, `alloc/aegis64` (64 KiB chunked arena), `sync/futex/aegis64`, `thread/aegis64`, `thread_local/key/aegis64` (`fs:[0]` `ThreadTlsBlock`), `time/aegis64`, `stdio/aegis64`, `fs/aegis64`, `net/connection/aegis64`, `env/aegis64`, `paths/aegis64`, `random/aegis64`.

## 2. Native Firefox Application (`Apps Sources/firefox/`)
- Package `firefox` (`v0.2.0`, MPL-2.0), built by `build.sh` with `-Zbuild-std=std,panic_abort --target x86_64-aegis64` into `firefox.elf` (+ `purple.gecko.apapplication`).
- UI and engine modules: `firefox_ui.rs`, `about_pages.rs`, `css_engine.rs`, `html_render.rs`, `js_engine.rs`, `extensions.rs`, `necko_h2.rs`, `necko_services.rs`, `themes.rs`, `net_http.rs`, `tls13.rs`, `nserror.rs`.
- Upstream crate dependencies are path-linked from `To be Ported Natively/firefox/` (git-ignored external tree).

## 3. Upstream Firefox 135.0 Integration Layers
- **Verified Native Crates (`To be Ported Natively/firefox/third_party/rust/`):** `app_units v0.7.3`, `cssparser v0.34.0`, `encoding_rs v0.8.35`, `euclid v0.22.10`, `unicode-bidi v0.3.15`, plus `base64`, `precomputed-hash`, `selectors`, `sha2`, `url`, `webrender_api`, and `xml-rs` in the native crate.
- **Blocked / Next Layers:** full upstream Stylo, WebRender/SWGL rasterizer, SpiderMonkey, DOM/Layout, Necko C++, and NSS remain unported (blocked on the C++20/libc/libcxx sysroot and host build tools). `std::process` still reports `fork`/`execve` as `ENOSYS`.
