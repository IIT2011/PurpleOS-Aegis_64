# Official Firefox 162.0 / Gecko Port Plan

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

Status: **Stage 0 complete, Stage 1 complete, Stage 2 in progress.**

The goal is to build Mozilla's official Firefox 162.0 `browser` application for
`x86_64-aegis64` with the smallest possible platform layer. Gecko is a large
POSIX/Linux program; the port therefore proceeds in gates. A gate is only
complete when the stated command succeeds on the target, not when the source
merely compiles on the host.

## Guardrails

- Official Mozilla source stays authoritative. Divergences are kept as numbered
  patches under `sdk/gecko/patches/` and applied by
  `sdk/gecko/apply-patches.sh`.
- Single-process operation is the first milestone. `fork`/`execve` are not
  available on Aegis64, so content processes, crash reporting, and the updater
  stay disabled until the single-process browser runs.
- The native Rust browser in `Apps Sources/firefox/` was the shipping
  fallback; **purged 2026-12-13 by user decision** (both copies deleted
  from the working tree, uncommitted). Gecko is now the only browser
  track; there is no fallback binary until G7/G8 land.
- No subsystem is rewritten in Rust unless it is required to satisfy an ABI that
  the official C/C++ implementation cannot use.

## Gate Overview

| Gate | Description | Exit criterion | Status |
| :--- | :--- | :--- | :--- |
| **G0** | Source integrity | Archive checksum matches Mozilla; version reads `162.0` | **COMPLETE** |
| **G1** | Host build environment | `mach` runs; `cmake`, `ninja`, `nasm`, `node`, `npm` present; `configure` reaches target compiler validation | **COMPLETE** |
| **G2** | Aegis64 C/C++ toolchain + sysroot | `clang`/`clang++` compile and link a C++17 program against the Aegis64 sysroot | **COMPLETE** |
| **G3** | C runtime + C++ runtime | Static `libc`, `libc++`, `libc++abi`, `libunwind` provide the symbols Gecko's configure probes require | **COMPLETE** (musl 1.2.5 PIC + LLVM 21.1.8 runtimes; full `mach configure` exit 0) |
| **G4** | NSPR + NSS | `nsprpub` and `security/nss` build for `x86_64-aegis64` | **COMPILING** in unified `mach build` (resume `sdk/gecko/build.sh -j4`; see `AI_RESUME.md`) |
| **G5** | SpiderMonkey | `js/src` builds and `js` shell links; JIT disabled; interpreter works | **COMPILING** in unified `mach build` (`--disable-jit`) |
| **G6** | Gecko platform layer | `toolkit/xre`, `xpcom`, `widget`, `gfx`, `netwerk`, `dom` link with Aegis64 backends | **IN PROGRESS, FROZEN 2026-12-13 by user request** (patches through `0031`; cargo finished, C++ through `dom/`; FT2 `gfxFT2FontList` wall hit, fix 0031 applied but unverified; widget compile + libxul link still to verify — resume per `AI_RESUME.md`) |
| **G7** | Single-process browser | `firefox` binary links with e10s, sandbox, updater, and crash reporter disabled | **BLOCKED on G6** |
| **G8** | Live Aegis64 launch | Browser window opens in QEMU, renders a local page, and exits cleanly | **BLOCKED on G7** |

## G0 — Source Integrity (complete)

- Firefox `162.0`, archive size `822,339,352` bytes.
- SHA-512 and SHA-256 recorded in `UPSTREAM_SOURCE.md`.
- Tree extracted to `gecko-src/firefox/`; `To be Ported Natively/firefox` is a
  symlink because `mach` rejects paths containing spaces.

## G1 — Host Build Environment (complete)

Installed from Termux packages and verified:

| Tool | Version |
| :--- | :--- |
| `clang` / `clang++` | 21.1.8 |
| `cmake` | 4.5.1 |
| `ninja` | 1.13.2 |
| `nasm` | 3.02 |
| `node` | 26.14.0 |
| `npm` | 12.2.3 |
| `rustc` / `cargo` | 1.100.1 |
| `python3` | 3.14 |

Host divergences required so far (see `PATCHES.md`):

1. `testing/mozbase/mozinfo/mozinfo/mozinfo.py` treats `platform.system() ==
   "Android"` as a Linux host.
2. The `prctl` seccomp probe in the same file falls back to `libc.so` and, if no
   libc can be loaded, reports sandboxing as available instead of aborting.
3. The Gecko source tree must live on a path without spaces.

`mach` optional Python wheels (`orjson`, `psutil`, `rtoml`, `zstandard`) have no
Android/aarch64 wheels and fail to build. `mach` reports them as optional and
continues; none are required for `configure`.

Configure walls passed so far:

1. `config.sub` rejected OS `aegis64` -> `0004-config-sub-aegis64.patch`.
2. Compiler probe reported kernel `unknown` because the LLVM `none` target does
   not define `__linux__` -> `0005-compiler-target-aegis64-kernel.patch` accepts
   `__aegis64__`, and the Clang wrappers define it.

## G2 — C/C++ Toolchain and Sysroot (in progress)

Needed on the target side:

- `x86_64-aegis64` Clang driver wrapper rewriting the target to
  `x86_64-unknown-linux-gnu` (LLVM has no `aegis64` triple, and the bare-metal
  `none` target deliberately disables linking).
- A sysroot with headers and static libraries: `libc`, `libm`, `libc++`,
  `libc++abi`, `libunwind`, and compiler builtins (`libclang_rt.builtins`).
- A linker script/CRT that matches `linker.ld` and the `_start` in
  `sdk/purple_crt`.
- C ABI coverage for what Gecko's configure probes and low-level code use:
  memory allocation, string/memory routines, file descriptors, `mmap`,
  `pthread`/futex, clocks, environment, locale stubs, and stdio.
- C++ ABI coverage: exceptions, RTTI, `operator new`/`delete`, thread-safe
  statics, and `std::` library headers.
- `dlopen` behavior: static linking, with a stub that resolves only symbols
  already linked into the binary.

Current assets: `sdk/purple_crt` provides a narrow C ABI (`malloc`, `free`,
`mem*`, `strlen`, futex, `_start`) and `sdk/purple_gecko_shim` provides native
widget/syscall glue. Neither is yet a general-purpose sysroot.

Sysroot strategy: Aegis64 already exposes the x86-64 `SYSCALL`/`SYSRET` entry
path and uses Linux-class numbers for the classic calls (`read 0`, `write 1`,
`open 2`, `close 3`, `mmap 9`, `munmap 11`, `brk 12`, `clone 56`, `exit 60`,
`futex 202`, `pipe2 293`, `getrandom 318`). The preferred base libc is therefore
musl: add an `aegis64` arch variant over its x86-64 syscall layer, return
`ENOSYS` for unsupported Linux calls, and build `libc.a` statically. `libc++`,
`libc++abi`, and `libunwind` then build against that libc. `sdk/purple_crt`
remains the Rust-side allocation/syscall layer and is linked into the final
binary, not used as the C library.

Exit commands:

```sh
sdk/gecko/toolchain/aegis64-clang++ -std=c++17 \
  -nostdlib++ -static sdk/gecko/probes/hello_cxx.cpp -o /tmp/aegis64-hello-cxx
readelf -h /tmp/aegis64-hello-cxx
```

## G3 — C Runtime and C++ Runtime

- Grow `purple_crt` into a libc with the symbol set reported by the G2 probe.
- Build `libc++`/`libc++abi`/`libunwind` from the LLVM release matching Clang
  21.1.8, statically, for `x86_64-unknown-none-elf` with Aegis64 syscall shims.
- Implement or stub locale, `iconv`, timezone, `getpwuid`, `sysconf`,
  `uname`, and `sysctl` surfaces that Gecko assumes.
- Keep `fork`/`execve` returning `ENOSYS`; single-process paths must not call
  them.

## G4 — NSPR and NSS

- Add an `aegis64` configure target to `nsprpub`.
- Provide pthread, file, clock, and `PR_*` primitives over Aegis64 syscalls.
- Build NSS with the freebl/softoken software backends; no PKCS#11 hardware,
  no `/dev/urandom` dependency (use `SYS_RANDOM`/`getrandom` equivalent).

## G5 — SpiderMonkey

- Configure with `--disable-jit` and the C++ interpreter only.
- Provide `mmap`/`mprotect` behavior compatible with the non-JIT allocator.
- Build `js` shell and run the interpreter smoke test inside Aegis64.

## G6 — Gecko Platform Layer

Replace or stub these host assumptions behind `xpcom`/`widget`/`gfx`/`netwerk`:

| Assumption | Aegis64 backend |
| :--- | :--- |
| X11 / Wayland | `sdk/purple_gecko_shim` native widget surface |
| fontconfig / FreeType | Aegis64 font provider over `sdk/gui/inter.rs` rasterizer |
| OpenGL / EGL | software compositor; WebRender software path |
| `fork` / `execve` | single-process only; `ENOSYS` |
| signals | minimal signal stubs; no async crash handling |
| `dlopen` | static symbol table stub |
| `/proc`, `/sys`, `sysconf` | static platform values + `SYS_*` queries |
| locale / ICU data | bundled ICU data file, fixed `C`/`en-US` locale |
| network | existing Aegis64 socket syscalls + TLS 1.3 stack |

## G7 — Single-Process Browser

Required configure switches (initial attempt):

```text
--enable-application=browser
--disable-tests
--disable-jemalloc
--disable-crashreporter
--disable-updater
--disable-sandbox
--disable-accessibility
--disable-webrtc
--disable-geckodriver
--disable-nodejs
--disable-wasm
--disable-jit
```

The exact set will be reduced as gates pass. The first artifact is a statically
linked `firefox` ELF with no dynamic section, matching the Rust app packaging
rules.

## G8 — Live Aegis64 Launch

- Boot `build/aegis64-uefi.img` in QEMU.
- Launch `firefox.elf` with a local `index.html`.
- Verify window creation, HTML/CSS layout, font rasterization, link hit testing,
  and clean shutdown.
- Record QEMU logs and a screenshot under `docs/firefox_rustification/`.

## Immediate Work Queue

1. Finish the `aegis64` configure target patch so `./mach configure` accepts
   `--target=x86_64-aegis64`.
2. Run `sdk/gecko/probe-configure.sh` and record the first concrete failure.
3. Build the sysroot probe: compile and link a C++17 program with exceptions and
   `std::string` against `purple_crt`.
4. Expand `purple_crt` until the probe passes.
5. Re-run Gecko `configure` and repeat until it reaches NSPR.
