# Firefox / Gecko Native Port Architecture for Purple OS

## Current Acceptance Stage
**Stage 4 of 19 — Official `mozilla-firefox/firefox` revision `c2d0c09e15789c8202dbc5fff072a3a579022264` inspected in `../firefox-upstream`; `libpurple_gecko_shim.a` (`#![no_std]` C-ABI staticlib + `include/purple_gecko_widget.h`) built and unit-tested (`4/4`).**  
Firefox itself has **not** been compiled, linked, or launched on Purple OS yet. Full upstream `mozilla-firefox/firefox` builds require `nasm`, `cbindgen`, Node.js, an `x86_64-aegis64` C++20/libc/libcxx sysroot, and OS process prerequisites listed below.

## Upstream Rust vs. C++ Component Classification (`c2d0c09e`)
- **Already Rust in Upstream (`Cargo.toml`, `gfx/webrender_bindings/Cargo.toml`):** `gkrust` (`toolkit/library/rust/`), `js/src/rust`, `netwerk/base/idna_glue`, `security/lockstore/lockstore_rs`, `services/application-services/components/viaduct-necko`, `webrender` + `swgl` (`sw_compositor`).
- **C++ Platform Layer Targeted via `libpurple_gecko_shim.a`:** `widget/` (`nsIWidget` / `HeadlessWidget` pattern), `mozglue/misc/`, `nsprpub/`, `toolkit/xre/nsAppRunner.cpp`.
- **C++ Requiring Extensive Compatibility Work:** SpiderMonkey (`js/src`), DOM/Layout, Necko HTTP/2/3, NSS, `ipc/chromium`.

## C-ABI Platform Boundary (`sdk/purple_gecko_shim/include/purple_gecko_widget.h`)
- Exports `purple_gecko_capabilities()`, `purple_gecko_validate_wx()`, `purple_widget_create()`, `purple_widget_destroy()`, `purple_widget_present_argb32()`, `purple_widget_poll_event()`, `purple_widget_notify()`, and `purple_widget_drop_sandbox_caps()`.

## Licensing & Trademark Boundaries
- Firefox upstream code is licensed primarily under **MPL-2.0** (with third-party notices preserved).
- Purple OS platform adapter files in `sdk/purple_gecko_shim/` are MPL-2.0 and isolated from Gecko core files so upstream patches remain minimal and rebaseable.
- Purple OS builds must not be represented as official Mozilla releases or use restricted Mozilla trademarks without authorization.

## Purple OS Platform Boundary (`sdk/purple_gecko_shim/`)
| Gecko Subsystem | Purple OS Backend Interface | Current Kernel Status |
| :--- | :--- | :--- |
| `widget/` (Windowing & Input) | `SYS_GUI_CREATE`, `SYS_GUI_PRESENT`, `SYS_GUI_POLL`, `SYS_GUI_CLOSE` | Implemented |
| `gfx/` (2D/WebRender fallback) | Tightly-packed XRGB8888/ARGB8888 software surface + `Aegis3D` stats | Software compositor active |
| `xpcom/threads` & `ipc/chromium` | `SYS_MMAP`, `SYS_MPROTECT` (W^X), `SYS_PURPLE_CHAN_*`, `posix_pipe` | `fork()` / `execve()` return `ENOSYS` |
| `netwerk/` (Sockets & DNS) | `src/net/socket.rs`, `src/net/tcp.rs`, `src/net/dns.rs` | IPv4 TCP/UDP/DNS implemented; TLS library port needed |
| `toolkit/system/gnome` | `SYS_GUI_NOTIFY` & Global Application Bar (`Panel::GlobalMenu`) | Implemented |
| `security/sandbox` | `SYS_PURPLE_SEC_CAP_DROP` + `containers.rs` memory limits | Capability drop implemented |

## Missing Prerequisites Before Full Gecko Build
1. `posix_fork()` and `posix_execve()` with per-task CR3 address-space cloning for Gecko content/GPU processes.
2. Userspace `pthread` / futex synchronization and C++20 standard library (`libcxx` / `libc`) sysroot targeting `x86_64-aegis64`.
3. Userspace TLS (`NSS` / `rustls`) integration over Purple OS sockets.
