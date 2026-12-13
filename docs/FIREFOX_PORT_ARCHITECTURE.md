# Firefox / Gecko Native Port Architecture for Purple OS

## Current Acceptance Stage
**Stage 5 of 19 — A native Pure-Rust Firefox application (`Apps Sources/firefox/`, `package = "firefox"`, `v0.2.0`) is implemented, compiled on `x86_64-aegis64`, and packaged as `purple.gecko.apapplication`; the `#![no_std]` C-ABI platform shim (`libpurple_gecko_shim.a` + `include/purple_gecko_widget.h`) is built and unit-tested (`4/4`).**

> **Superseded (2026-12-13):** the Pure-Rust fallback described below was purged by user decision; the Gecko port (incl. the shim, now at `applications/firefox/sdk/purple_gecko_shim/`) is canonical in the applications repository. This document is retained as historical record; see `docs/APP_REPOSITORY_SEPARATION.md`.  
This is **not** an official Mozilla Firefox/Gecko build. Full upstream `mozilla-firefox/firefox` (revision `c2d0c09e15789c8202dbc5fff072a3a579022264`) still requires `nasm`, `cbindgen`, Node.js, an `x86_64-aegis64` C++20/libc/libcxx sysroot, and the OS process prerequisites listed below.

## Native Browser Application (`Apps Sources/firefox/`)
The former `purple-gecko-browser` demonstrator is now the `firefox` crate. It is a from-scratch browser shell that consumes selected upstream Mozilla Rust crates (vendored from the out-of-tree `To be Ported Natively/firefox/` source tree) without compiling Gecko C++.

| Module | Responsibility |
| :--- | :--- |
| `main.rs` | Application shell: startup info, tab model, URL editing, event loop, bookmarks/history/downloads, navigation |
| `firefox_ui.rs` | Proton-style desktop UI: tab strip, URL bar, toolbars, hover states, live scrollbars, context menu, DevTools drawer (via `webrender_api` display lists) |
| `about_pages.rs` | Official-style `about:` pages (`newtab`, `home`, `addons`, `preferences`, `history`, `bookmarks`, `downloads`, `config`, `support`, `privatebrowsing`) |
| `html_render.rs` | HTML parsing and layout/paint primitives |
| `css_engine.rs` | Selector matching and cascade over `selectors` + `cssparser` |
| `js_engine.rs` | Pure-Rust ECMAScript subset: lexer, AST, scoped interpreter, step-budget sandbox, DOM bindings |
| `extensions.rs` | WebExtensions Manifest V2/V3 runtime: manifest parsing, host/tracker rules, content-script CSS/JS injection |
| `necko_h2.rs` | HTTP/2 framing + HPACK (RFC 7540/7541) and HTTP/3/QUIC v1 framing |
| `necko_services.rs` | Cookie jar (RFC 6265), HTTP cache, HSTS |
| `themes.rs` | Built-in Firefox light/dark/alpenglow and Nova theme palettes |
| `net_http.rs` | HTTP/1.1 transport |
| `tls13.rs` | TLS 1.3 handshake and record layer |
| `nserror.rs` | `nsresult`-style error codes |

Build/packaging: `Apps Sources/firefox/build.sh` produces `build/firefox.elf` and signs `build/purple.gecko.apapplication` with the `gecko_publisher` key (falling back to `keys/gecko_publisher.pem`).

## Upstream Rust vs. C++ Component Classification (`c2d0c09e`)
- **Already Rust in Upstream (`Cargo.toml`, `gfx/webrender_bindings/Cargo.toml`):** `gkrust` (`toolkit/library/rust/`), `js/src/rust`, `netwerk/base/idna_glue`, `security/lockstore/lockstore_rs`, `services/application-services/components/viaduct-necko`, `webrender` + `swgl` (`sw_compositor`).
- **C++ Platform Layer Targeted via `libpurple_gecko_shim.a`:** `widget/` (`nsIWidget` / `HeadlessWidget` pattern), `mozglue/misc/`, `nsprpub/`, `toolkit/xre/nsAppRunner.cpp`.
- **C++ Requiring Extensive Compatibility Work:** SpiderMonkey (`js/src`), DOM/Layout, Necko HTTP/2/3, NSS, `ipc/chromium`.

## C-ABI Platform Boundary (`sdk/purple_gecko_shim/include/purple_gecko_widget.h`)
- Exports `purple_gecko_capabilities()`, `purple_gecko_validate_wx()`, `purple_widget_create()`, `purple_widget_destroy()`, `purple_widget_present_argb32()`, `purple_widget_poll_event()`, `purple_widget_notify()`, and `purple_widget_drop_sandbox_caps()`.

## Licensing & Trademark Boundaries
- Firefox upstream code is licensed primarily under **MPL-2.0** (with third-party notices preserved).
- Purple OS platform adapter files in `sdk/purple_gecko_shim/` and the native `firefox` crate are MPL-2.0 and isolated from Gecko core files so upstream patches remain minimal and rebaseable.
- Purple OS builds must not be represented as official Mozilla releases or use restricted Mozilla trademarks without authorization.

## Purple OS Platform Boundary (`sdk/purple_gecko_shim/`)
| Gecko Subsystem | Purple OS Backend Interface | Current Kernel Status |
| :--- | :--- | :--- |
| `widget/` (Windowing & Input) | `SYS_GUI_CREATE`, `SYS_GUI_PRESENT`, `SYS_GUI_POLL`, `SYS_GUI_CLOSE` | Implemented |
| `gfx/` (2D/WebRender fallback) | Tightly-packed XRGB8888/ARGB8888 software surface + `Aegis3D` stats | Software compositor active |
| `xpcom/threads` & `ipc/chromium` | `SYS_MMAP`, `SYS_MPROTECT` (W^X), `SYS_PURPLE_CHAN_*`, `posix_pipe`, `SYS_CLONE`/`SYS_FUTEX` | Threads + futex implemented; `fork()` / `execve()` return `ENOSYS` |
| `netwerk/` (Sockets & DNS) | `src/net/socket.rs`, `src/net/tcp.rs`, `src/net/dns.rs` | IPv4 TCP/UDP/DNS implemented; userspace TLS 1.3 present, live `https://` verification pending |
| `toolkit/system/gnome` | `SYS_GUI_NOTIFY` & Global Application Bar (`Panel::GlobalMenu`) | Implemented |
| `security/sandbox` | `SYS_PURPLE_SEC_CAP_DROP` + `containers.rs` memory limits | Capability drop implemented |

## Missing Prerequisites Before Full Gecko Build
1. `posix_fork()` and `posix_execve()` with per-task CR3 address-space cloning for Gecko content/GPU processes.
2. Userspace `pthread` / futex synchronization and a C++20 standard library (`libcxx` / `libc`) sysroot targeting `x86_64-aegis64`.
3. Userspace NSS (or `rustls`) certificate validation with a verified trust store over Purple OS sockets.
