# Build Status

## Verified Builds (`exit 0`)
- `sdk/purple_std_probe` (`-Zbuild-std=std,panic_abort --target x86_64-aegis64.json`) — compiled & linked against `../rust-std-aegis64/library/std` (`alloc`, `random`, `sync`, `thread`, `thread_local`, `time`, `fs`, `stdio`, `pipe`, `process`, `net`) and upstream Firefox crates from `To be Ported Natively/firefox/` (`app_units v0.7.3`, `cssparser v0.34.0`, `encoding_rs v0.8.35`, `euclid v0.22.10`, `unicode-bidi v0.3.15`, `url v2.5.4`, `selectors v0.26.0`, `webrender_api v0.62.0`, `etagere v0.2.13`, `plane-split v0.18.0`, `sha2 v0.10.8`, `flate2 v1.0.30`, `bincode v1.3.3`, `regex v1.9.4`), packaged as `build/applications/purple.stdprobe.apapplication`.
- `Apps Sources/firefox` (package `firefox` `v0.2.0`, `-Zbuild-std=std,panic_abort --target x86_64-aegis64.json`) — compiled, linked into `build/firefox.elf`, and packaged as `build/applications/purple.gecko.apapplication` with the vendored crates (`app_units`, `base64`, `cssparser`, `encoding_rs`, `flate2`, `precomputed-hash`, `selectors`, `sha2`, `unicode-bidi`, `url`, `webrender_api`, `xml-rs`, `ttf-parser`) plus `src/tls13.rs`, `src/necko_h2.rs`, and `src/js_engine.rs`.
- `sdk/purple_gecko_shim` (`purple-gecko-shim`) & Pure-Rust `sdk/purple_crt` (`libpurple_crt.a`, `x86_64-unknown-none`) linked with test-only `cpp_abi_test.o` -> `sdk/purple_crt/build/cpp_gecko_abi_test.elf` (`2.7M`) — compiled & linked (`0` C/C++ implementation files).
- `aegis64` kernel (including `src/kernel/app_runtime.rs` `map_memory()` thread-heap ownership fix, `reclaim_task_at()` shared-CR3 reclamation, and `cr3`-scoped futexes) + `Aegisx64.efi` + `build/aegis64-uefi.img` (`256 MiB`) — compiled, signed & packaged.

## External Source Tree Requirement
The Firefox crate's path dependencies live in `To be Ported Natively/firefox/`, which is intentionally **git-ignored**. `Apps Sources/firefox/build.sh` fails if that tree is absent; the kernel and the other signed applications build without it.

## Failed / Blocked Builds
- Full Firefox 135.0 `mach` / Stylo / WebRender (`glslopt`) / SpiderMonkey build — **BLOCKED** (no `x86_64-aegis64` C++ cross-toolchain/`libstdc++`, missing GL/SWGL backend, missing host tools `nasm`, `cbindgen`, `node`, `npm`, `cmake`, `ninja`, and full C++ subsystem Rust rewrites).
