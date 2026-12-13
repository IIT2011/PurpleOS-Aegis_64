# Gecko / Firefox Dependency Map for Purple OS (`Aegis64`)

**Upstream Reference:** `https://github.com/mozilla-firefox/firefox` (`c2d0c09e15789c8202dbc5fff072a3a579022264`), vendored locally under the git-ignored `To be Ported Natively/firefox/` tree.

> **Native alternative (purged 2026-12-13):** the former `Apps Sources/firefox/` Pure-Rust browser was deleted; the Gecko port is canonical in the applications repository (`applications/firefox/`). It was a from-scratch Pure-Rust browser that links the ready Rust crates below (`encoding_rs`, `app_units`, `cssparser`, `selectors`, `url`, `webrender_api`, `xml-rs`, `base64`, `sha2`, `flate2`, `unicode-bidi`) and ships its own HTML/CSS/JS/Necko/TLS layers. The matrix tracks upstream Firefox/Gecko compilation, not that application.

## 1. Subsystem Dependency & Readiness Matrix

| Gecko Subsystem | Upstream Language | Key Dependencies | Purple OS Status | Exact Blocker / Gap |
| :--- | :--- | :--- | :--- | :--- |
| **`encoding_rs` (0.8.44)** | Rust (`no_std` + `alloc`) | None (`default-features = false`) | **Compiles & Links** | Ready for `x86_64-unknown-none` |
| **`app_units` (0.7.8)** | Rust (`std`) | `std::iter::Sum`, `std` prelude | **Blocked (`std` required)** | Does not declare `#![no_std]`; needs `std` target |
| **`widget/` (`nsIWidget` / `PurpleWidget`)** | C++20 + Rust FFI | `libpurple_gecko_shim.a`, `SYS_GUI_*` | **C++ Cross-Compiles & Links** | Needs full `nsIWidget` XPCOM headers + `libcxx` |
| **`xpcom/rust/nserror` & `nsstring`** | Rust (`std`) | `std`, `mozbuild` objdir codegen | **Adapted (`nserror` `#![no_std]`)** | Upstream crate requires `std` + `mach` objdir |
| **`gfx/wr/webrender` & `swgl`** | Rust + C++ (`swgl`) | `std`, `rayon`, `num_cpus`, `euclid`, `swgl` C++ | **Blocked** | Needs `std` target + `pthread`/futex + `libcxx` |
| **`servo/components/style` (Stylo)** | Rust (`std`) | `std`, `cssparser`, `selectors`, `rayon`, `bindgen` | **Blocked** | Needs `std`, `bindgen`/`cbindgen`, Gecko C++ headers |
| **`parser/html`** | C++ (generated from Java/Rust) | XPCOM, `nsIDocument`, `encoding_rs`, `std` | **Blocked** | Needs C++20/libc/libcxx sysroot + XPCOM |
| **`js/src` (SpiderMonkey)** | C++20 + Rust (`js/src/rust`) | `std`, `pthread`, W^X JIT / interpreter, ICU | **Blocked** | Needs `libc`/`libcxx`, `pthread`, ICU, W^X JIT path |
| **`netwerk/` (Necko) & `security/nss`** | C++ + Rust (`neqo`, `viaduct`) | NSPR, NSS, `pthread`, POSIX sockets, TLS roots | **Blocked** | Needs NSPR/NSS port + `std`; Purple `necko_h2.rs` (HTTP/2 + HPACK, HTTP/3 framing) and `tls13.rs` cover the native app only |
| **`ipc/chromium` & Multiprocess** | C++20 | `fork()` / `execve()` / `socketpair` / shared mem | **Blocked** | `posix_fork()` & `posix_execve()` return `ENOSYS` |

## 2. Host Toolchain & OS Prerequisites Needed for Full Firefox Build
1. **Host Build Tools:** `nasm`, `cbindgen`, Node.js (absent in current Termux host).
2. **Target Sysroot (`x86_64-aegis64`):** Userspace `libc` (`musl`/custom), `libc++`/`libcxxabi`, `pthread` + `SYS_FUTEX`, and Rust `std` target support.
3. **Process & Security Primitives:** `posix_fork()` / `posix_spawn()` + `posix_execve()` with isolated per-process CR3 address spaces for Gecko content/GPU processes.
4. **TLS & PKI:** Userspace NSS or `rustls` certificate verification over Purple OS sockets.
