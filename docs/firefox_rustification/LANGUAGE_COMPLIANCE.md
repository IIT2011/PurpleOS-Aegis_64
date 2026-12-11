# Language Compliance Audit

- **Kernel (`src/kernel/`, `src/mm/`, `src/fs/`, `src/net/`, `src/drivers/`, `src/security/`):** Pure Rust (plus existing x86_64 context-switch assembly `src/kernel/switch.s` and boot/CPU stubs).
- **Userspace Runtime (`sdk/purple_crt/`, `../rust-std-aegis64/library/std/src/sys/*/aegis64.rs`):** 100% Pure Rust (`0` C/C++ implementation files in `sdk/purple_crt/` or `std` `aegis64` PAL).
- **Host Tooling (`scripts/*.py`, `scripts/*.sh`):** Python and Bash build/signing/QEMU orchestration scripts (host-only).
- **Upstream Mozilla Firefox 135.0 (`To be Ported Natively/firefox/`):** Unmodified upstream archive staged in the git-ignored external tree; currently compiled & executed crates (`app_units`, `cssparser`, `encoding_rs`, `euclid`, `unicode-bidi`) are Pure Rust. Remaining upstream C/C++ subsystems (SpiderMonkey, Gecko DOM/Layout, Necko, NSS, XPCOM) are not yet rewritten and remain blocked at Gate D/E/H. The Pure-Rust UI and engine modules in `Apps Sources/firefox/` are original Purple OS code.
