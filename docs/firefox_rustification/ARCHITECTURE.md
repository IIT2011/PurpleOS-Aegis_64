# Firefox Rustification Architecture (`x86_64-aegis64`)

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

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
- Package `firefox` (`v0.2.0`, MPL-2.0), built by `build.sh` with `-Zbuild-std=std,panic_abort --target x86_64-aegis64` into `firefox.elf` (+ `purple.gecko.apapplication` when the publisher key is available).
- UI and engine modules: `firefox_ui.rs`, `about_pages.rs`, `real_engine.rs`, `wr.rs`, `css_engine.rs`, `html_render.rs`, `js_engine.rs`, `extensions.rs`, `necko_h2.rs`, `necko_services.rs`, `themes.rs`, `net_http.rs`, `tls13.rs`, `nserror.rs`.
- **The crate now builds from crates.io and no longer requires the git-ignored `To be Ported Natively/firefox/` tree.** `cssparser v0.34`, `selectors v0.26`, `app_units`, `encoding_rs`, `flate2`, `sha2`, `unicode-bidi`, `url`, and `xml-rs` are resolved as normal registry dependencies. The unpublished `webrender_api v0.62.0` is replaced by the local `src/wr.rs` compatibility stub (display lists are only counted; actual pixels come from `tiny-skia`).

## 3. Real Engine Vertical Slice (`src/real_engine.rs`)
Fetched HTML pages now render through an actual browser pipeline instead of the legacy node list renderer:
1. **HTML5 parse** — `html5ever 0.40.1` + `markup5ever_rcdom 0.40.1`, spec-compliant tree construction.
2. **CSS cascade** — inline `<style>` blocks plus up to four external `<link rel="stylesheet">` resources fetched and inlined by the fetch worker; simple compound selectors (`tag`, `.class`, `#id`, `tag.class#id`), specificity ordering, inline `style=""`, colors, spacing, borders, radii, font size/weight, `display:flex`, percentage widths, and text alignment.
3. **Layout** — `taffy 0.16.1` block/flex layout with a text measure function driven by real glyph advances.
4. **Paint** — `tiny-skia 0.12.0` vector rectangles/rounded paths and `ab_glyph 0.2.33` glyph outlines, blitted into the existing ARGB32 surface (`purple_widget_present_argb32`).
5. **Interaction** — page-space link boxes are produced during layout and registered as `HitAction::Navigate` regions; scrolling uses the engine's measured content height.

Deliberate limits of this slice: no JavaScript execution in the engine pipeline, no image decoding, no tables/grid/positioned layout, no media queries, no web fonts, and only simple selectors (descendant/child/pseudo selectors are skipped rather than mis-applied).

## 4. Upstream Firefox Integration Layers (Not Used by the Default Build)
- `To be Ported Natively/firefox/` still contains unmodified upstream Firefox/Gecko source when staged locally, but the native app no longer path-links it.
- **Blocked / Next Layers:** full upstream Stylo, WebRender/SWGL rasterizer, SpiderMonkey, DOM/Layout, Necko C++, and NSS remain unported (blocked on the C++20/libc/libcxx sysroot and host build tools). `std::process` still reports `fork`/`execve` as `ENOSYS`.
