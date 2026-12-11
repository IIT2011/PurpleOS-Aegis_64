# Firefox Rustification Architecture (`x86_64-aegis64`)

## 1. Kernel / Userspace Boundary (`Aegis_64`)
- **Process & Thread Model (`src/kernel/task.rs`, `src/kernel/switch.s`):**
  - Processes own their PML4 (`owns_cr3 = true`) and are loaded from signed `.apapplication` bundles (`apexec` + `AegisDetect`).
  - Threads spawned via `SYS_CLONE (56)` share the parent `cr3` (`owns_cr3 = false`), inherit ref-counted `OPEN_FILE_TABLE` descriptors (`retain_fd_table_refs()`), run with independent `IA32_FS_BASE` (`0xC000_0100`) restored in `schedule()` and preserved across `enter_user_mode`, and clear/wake `clear_child_tid` via `SYS_FUTEX (202)` on exit.
  - Shared-CR3 heap allocations (`SYS_ALLOC = 0x1108`, `SYS_FREE = 0x1109`) scan `native_heap` across all active tasks sharing `cr3`.
- **Userspace `std` PAL (`../rust-std-aegis64/library/std/src/sys/`):**
  - Target spec: `x86_64-aegis64.json` (`os = "aegis64"`, `code-model = "large"`, `relocation-model = "static"`, `panic-strategy = "abort"`).
  - Pure-Rust PAL modules: `pal/aegis64`, `alloc/aegis64` (64 KiB chunked arena), `sync/futex/aegis64`, `thread/aegis64`, `thread_local/key/aegis64` (`fs:[0]` `ThreadTlsBlock`), `time/aegis64`, `stdio/aegis64`, `fs/aegis64`, `net/connection/aegis64`, `env/aegis64`, `paths/aegis64`, `random/aegis64`.

## 2. Upstream Firefox 135.0 Integration Layers
- **Verified Native Crates (`../firefox-135.0/third_party/rust/`):** `app_units v0.7.3`, `cssparser v0.34.0`, `encoding_rs v0.8.35`, `euclid v0.22.10`, `unicode-bidi v0.3.15`.
- **Blocked / Next Layers:** `selectors v0.26.0` (blocked on `derive_more` workspace version resolution `0.99` vs `1.0.0-beta.2`), `url v2.5.4` (blocked on `cfg-if` lock mismatch), `rustls` (not yet vendored/integrated), `std::process` (`fork`/`execve` return `ENOSYS`), Stylo, WebRender, SpiderMonkey, DOM, and Firefox UI.
