# Build Status

## Verified Builds (`exit 0`)
- `sdk/purple_std_probe` (`-Zbuild-std=std,panic_abort --target x86_64-aegis64.json`) — compiled & linked against `../rust-std-aegis64/library/std` (`alloc`, `random`, `sync`, `thread`, `thread_local`, `time`, `fs`, `stdio`, `pipe`, `process`, `net`) and upstream `../firefox-135.0/` crates (`app_units v0.7.3`, `cssparser v0.34.0`, `encoding_rs v0.8.35`, `euclid v0.22.10`, `unicode-bidi v0.3.15`, `url v2.5.4`, `selectors v0.26.0`, `webrender_api v0.62.0`, `etagere v0.2.13`, `plane-split v0.18.0`, `sha2 v0.10.8`, `flate2 v1.0.30`, `bincode v1.3.3`, `regex v1.9.4`), packaged as `build/applications/purple.stdprobe.apapplication`.
- `Apps Sources/purple-gecko-browser` (`-Zbuild-std=std,panic_abort --target x86_64-aegis64.json`) — compiled, linked, and packaged as `build/applications/purple.gecko.apapplication` (`v0.2.0`) with upstream `../firefox-135.0/` crates (`app_units`, `base64`, `cssparser`, `encoding_rs`, `flate2`, `precomputed-hash`, `selectors`, `sha2`, `unicode-bidi`, `url`, `webrender_api`, `xml-rs`) plus `src/tls13.rs`.
- `sdk/purple_gecko_shim` (`purple-gecko-shim`) & Pure-Rust `sdk/purple_crt` (`libpurple_crt.a`, `x86_64-unknown-none`) linked with test-only `cpp_abi_test.o` -> `sdk/purple_crt/build/cpp_gecko_abi_test.elf` (`2.7M`) — compiled & linked (`0` C/C++ implementation files).
- `aegis64` kernel (including `src/kernel/app_runtime.rs` `map_memory()` thread-heap ownership fix) + `Aegisx64.efi` + `build/aegis64-uefi.img` (`256 MiB`) — compiled, signed & packaged.

## Failed / Blocked Builds
- Full Firefox 135.0 `mach` / Stylo / WebRender (`glslopt`) / SpiderMonkey build — **BLOCKED** (no `x86_64-aegis64` C++ cross-toolchain/`libstdc++`, missing GL/SWGL backend, missing host tools `nasm`, `cbindgen`, `node`, `npm`, `cmake`, `ninja`, and full C++ subsystem Rust rewrites).
