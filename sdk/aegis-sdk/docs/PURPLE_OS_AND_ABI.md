# Purple OS and the ABI — what an application can actually use

For developers who should not have to reverse-engineer the kernel.
Canonical sources (kernel repo): `docs/AEGIS64_USERSPACE_ABI.md`,
`docs/PURPLE_GUI_ABI.md`, `sdk/gui/purple_gui.h`.

## Layers (do not confuse them)

1. **Executable formats** — on-disk truth: `.apapplication` (signed
   bundle) containing an APEXEC executable; `.apdrv` for kernel modules
   (see `DRIVER_DEVELOPMENT.md`). Format metadata grants nothing.
2. **Kernel syscalls** — the only way in: x86-64 `syscall`, number in
   `rax`, args `rdi/rsi/rdx/r10/r8/r9`, result in `rax` (negative =
   `-errno`), `rcx`/`r11` clobbered. Two families matter to apps:
   - POSIX table (files/process/sockets…) — primarily for Linux-ABI
     (musl) guests via execve, not the GUI app path.
   - GUI/runtime range `0x1100..0x111E` — the native app interface.
3. **Runtime libraries** — `purple-application-api` (this SDK) wraps the
   GUI range safely; the C header is the reference. Wrappers check
   arguments client-side and return `AbiError` instead of raw syscalls.
4. **Manifests** — `app.toml` (source-side, this repo) becomes the
   336-byte bundle header at packaging time. Capabilities requested
   there are enforced by kernel policy, never self-granted.

## Native app lifecycle

Bundle installed (system image or user slot) → AegisDetect verifies
signature + trust policy → loader maps APEXEC into a private Ring-3
address space (W^X enforced; user base `0x8000_0000_0000` per the linker
script) → `_start` runs with a 16-byte-aligned stack → optional initial
window from the signed manifest geometry → app presents frames and polls
16-byte events → exit/close tears down windows, handles, and memory.
Reaching for unlisted syscalls returns `-EPERM`.

## What exists for GUI-ABI apps (ABI v1)

- Windows: create/close/size/present (copy-based XRGB8888; ARGB8888 with
  glass), input events (pointer/key/focus/resize/close/overflow).
- Memory: `alloc`/`free` whole mappings (zeroed, writable, non-exec;
  per-process limits documented upstream).
- Console: serial write (`0x1107`, CONSOLE cap), yield/getpid/exit.
- Shell: command execution through the signed command database
  (`0x110a/0x110b`, bit 0x04 cap) — a fixed builtin set, no raw devices.
- Desktop services: preferences (Settings-owned writes), notifications,
  clipboard (focused-window reads; private entries never stored).
- DNS resolution (`0x111D`) and HTTPS root bundle (`0x111E`) — see the
  network template for exact semantics.
- App-id-gated calls: install/remove (`purple.files` only), profile
  switching (`purple.settings` only), monitor snapshot/control
  (`purple.monitor` only). These are kernel-enforced by app id, not by
  capability bits — do not copy the ids.

## What does not exist (plan around it)

- **General filesystem access** for GUI apps: no open/read/write
  capability in ABI v1. Ship data in bundle resources/metadata instead.
- **Sockets/connect/TLS client** for GUI apps: DNS only. (POSIX guests
  have a fuller socket surface via the userspace ABI.)
- Toolkit/widgets, IME, accessibility service, guest GPU API, argv/env/
  stdin conventions, dynamic libraries, AVX, ELF TLS in ABI v1 images.
- Signal delivery frames (syscall returns `-ENOSYS` upstream).

## Memory and process notes

- Entrypoint `_start`, static linking, no init/fini. General registers
  start cleared; preserve callee-saved registers across syscalls
  (the ABI clobbers only `rcx`/`r11` plus return register).
- Heap = explicit `alloc` mappings; free by exact base. There is no
  implicit malloc unless your app brings one (portable allocators must
  sit on `alloc` or on POSIX guests' brk/mmap).
- Tasks are isolated: handles are scoped per task and invalidated on
  close/exit. The compositor owns the framebuffer — present copies.
- Threads: no GUI-ABI threading API; scheduling is cooperative at
  syscall/poll boundaries (`yield`, `sleep_ticks`).

## Error-handling convention

Kernel returns negative errno in `rax`. The Rust API maps these to
`AbiError::Kernel(errno)`; client-side validation (e.g. DNS host length,
console_write ≤256 B) returns `AbiError::InvalidInput` *before* any
syscall, mirroring kernel `-EINVAL` rules. On host targets every syscall
wrapper returns `UnsupportedHost` — code must handle it, never unwrap
blindly. Treat any negative result as failure; never retry blindly.

## Stability

GUI ABI v1 numbers/layouts above are the stable surface this SDK binds.
Bit 0x04 is named SHELL in the GUI header and STORAGE in the bundle spec
(same bit) — see ADR-0002 in the repo root docs. Anything described as
absent/experimental above may change only via kernel-coordinated ABI
revision, which the SDK would surface as a versioned update.
