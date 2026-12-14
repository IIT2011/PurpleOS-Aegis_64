# Language Compliance Audit

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

- **Kernel (`src/kernel/`, `src/mm/`, `src/fs/`, `src/net/`, `src/drivers/`, `src/security/`):** Pure Rust (plus existing x86_64 context-switch assembly `src/kernel/switch.s` and boot/CPU stubs).
- **Userspace Runtime (`sdk/purple_crt/`, `../rust-std-aegis64/library/std/src/sys/*/aegis64.rs`):** 100% Pure Rust (`0` C/C++ implementation files in `sdk/purple_crt/` or `std` `aegis64` PAL).
- **Host Tooling (`scripts/*.py`, `scripts/*.sh`):** Python and Bash build/signing/QEMU orchestration scripts (host-only).
- **Native Firefox Application (`Apps Sources/firefox/`):** Pure Rust. The default engine path uses `html5ever`, `markup5ever_rcdom`, `taffy`, `tiny-skia`, and `ab_glyph` from crates.io; the former `webrender_api` dependency is replaced by the local `src/wr.rs` stub. No C/C++ implementation files are linked into `firefox.elf`.
- **Upstream Mozilla Firefox 162.0 (`gecko-src/firefox/`, symlinked as `To be Ported Natively/firefox/`):** Unmodified upstream archive may be staged in the git-ignored external tree, but the native app no longer path-links it. Remaining upstream C/C++ subsystems (SpiderMonkey, Gecko DOM/Layout, Necko, NSS, XPCOM) are not rewritten and remain blocked at Gate D/E/H. The Pure-Rust UI and engine modules in `Apps Sources/firefox/` are original Purple OS code.
