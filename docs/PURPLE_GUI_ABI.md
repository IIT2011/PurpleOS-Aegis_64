# Purple OS GUI runtime ABI v1

The Rust VLC frontend uses the published startup, size, event, and present calls. Presentation passes the entire tightly packed framebuffer in bytes. Software rendering remains available while the experimental hardware queue is unavailable.

Purple Desktop owns the framebuffer. Native clients run in isolated x86-64 Ring 3 tasks and draw into kernel-owned windows through a copy-based interface. A client owns only the window handles issued to its task. Closing or terminating the task releases its windows and process memory.

## Build and deploy

An unprotected debug kernel can opt into `development-sudo` for Terminal testing. The matching Terminal build prompts for a test password without echoing or recording it. It authenticates one invocation at a time. The broker accepts normal Terminal commands and explicit administrative handlers for identity, filesystem operations, network configuration, and command database and search path maintenance. Protected and release kernels reject builds with this feature enabled.

To configure local profiles, pass a text file to `build/mkaegisfs_disk --account-profile <file> --signing-key <creator-key>`. The file starts with `APACCOUNT1`, followed by one `<username> <uid> <gid>` record per line (a single-line `APACCOUNT1 <username> <uid> <gid>` remains supported). Use nonzero, unique UIDs and GIDs, and unique usernames of up to 21 ASCII letters, digits, hyphens, or underscores. The image builder signs the complete file and the kernel verifies it before starting native apps. Settings can switch between the signed profiles, close other GUI apps, and load the selected profile's preferences and app catalog. Filesystem access is not yet isolated between profiles. Older images without a profile use `User` with UID and GID 1000.

Build a freestanding, statically linked x86-64 ELF with entry symbol `_start` using `sdk/gui/purple_gui.ld`. Use `sdk/gui/purple_gui.h` for the C interface. The entry point starts with a 16-byte-aligned stack and cleared general registers. Query the ABI version and startup record with syscalls before using the desktop. The kernel preserves x87 and SSE state between userspace tasks. AVX, ELF TLS, dynamic libraries, and a hosted C runtime are outside ABI v1.

Use `scripts/package_gui_app.py pack` to convert the ELF to APEXEC and sign its `.apapplication` bundle with an Ed25519 private key. The tool prints the public-key policy entry. The system administrator puts the approved entries in an `APTRUST1` policy and signs it with `scripts/package_gui_app.py sign-policy` and the Creator key. Do not put private keys in the bundle or disk image.

The policy is UTF-8 ASCII text. Its first line is `APTRUST1`. Each subsequent line contains the application ID, the 64 lowercase hex digits of the publisher's raw Ed25519 public key, a hexadecimal capability ceiling, and the decimal priority ceiling, separated by whitespace. The Creator signs `PurpleOS/APP-TRUST/v1`, a NUL byte, then the complete policy bytes. The detached signature is 512 ASCII hex digits. The kernel loads a verified boot-scoped snapshot. Key removal takes effect on reboot with the updated signed policy. The format has no hardware-backed rollback counter.

Stage the bundle, `trust.policy` and `trust.policy.sig` using `build/mkaegisfs_disk --applications-dir <directory> --signing-key <creator-key>`. The disk builder installs the files in `/System/Applications/` and includes them in the signed system component manifest. Rebuild the system image to deploy changes. Launch with the P menu or `launch <app-id>` in AegisShell. Menu entries come from the boot policy and installed filenames. Every launch still verifies the actual bundle and executable. The system launches with an empty application catalog when no trust policy is installed.

AegisFS v2 limits the canonical app ID to 21 bytes. Bundle size limits differ by stage: the packer (`scripts/package_gui_app.py`) caps a signed bundle at 32 MiB including executable, resources, metadata and manifest; the kernel launcher/installer accepts up to 128 MiB (`apapplication::MAX_BUNDLE_BYTES`, a fixed cap independent of the AegisFS format); a standalone APEX image passed to `execve` is capped at 32 MiB. The first client window uses the signed title and dimensions, constrained by the active framebuffer. Up to four windows per task share the compositor's global window limit.

## Calls

Use the x86-64 `syscall` instruction. The number is in RAX, the first three arguments in RDI, RSI, and RDX, and the signed return value is in RAX. RCX and R11 are clobbered. Negative values are errno codes. The kernel rejects calls outside this table and the explicitly allowed process calls.

| Number | Arguments | Result |
| --- | --- | --- |
| 0x1100 | None | GUI ABI version |
| 0x1101 | None | Address of the immutable 64-byte startup record |
| 0x1102 | NUL-terminated UTF-8 title, width, height | New task-owned window handle |
| 0x1103 | Window handle | Close an owned window |
| 0x1104 | Window handle, pixels, byte count | Copy one complete XRGB8888 frame; ARGB8888 when glass mode is enabled |
| 0x1105 | Window handle, writable event address | 1 for one event, 0 for an empty queue |
| 0x1106 | Window handle | Width in high 32 bits and height in low 32 bits |
| 0x1107 | UTF-8 input address, length | Write up to 256 bytes to serial with Console permission |
| 0x1108 | Nonzero byte count | Map zeroed, writable and nonexecutable memory |
| 0x1109 | Mapping base | Free the entire mapping at that exact base |
| 0x110c | Window handle, enabled (0 or 1) | Enable or disable live backdrop glass for an owned window |
| 0x110e | NUL-terminated key, writable destination, capacity | Read a shared desktop preference; returns its byte length |
| 0x110f | NUL-terminated key, value, byte length | Set a preference from Purple Settings; `0` means persisted, `1` means session-only |
| 0x1110 | NUL-terminated title, NUL-terminated body, notification level (0–3) | Add a bounded notification; returns its ID |
| 0x1111 | NUL-terminated text, private flag (0 or 1) | Add text to clipboard history; private text is discarded |
| 0x1112 | Newest-first history index, writable output, capacity (up to 256) | Read an entry only while the calling app owns a focused window |
| 0x1113 | NUL-terminated bundle path inside the current user's home | Purple Files installs a publisher-authorized GUI bundle; returns 0 on success |
| 0x1114 | NUL-terminated installed bundle path inside the current user's home | Purple Files removes a stopped user app and its launcher registration |
| 0x1115 | PIN byte pointer and length (4–12 ASCII digits) | Set a persistent per-profile desktop lock verifier; `purple.settings` only |
| 0x1116 | None | Read signed profile count in high 32 bits and active index in low 32 bits; `purple.settings` only |
| 0x1117 | Profile index | Switch signed profile; closes other native apps and reloads preferences/catalog; `purple.settings` only |
| 0x1118 | None | Read monotonic 100 Hz PIT tick counter (`u64`) for frame pacing and telemetry deltas |
| 0x1119 | Writable `MonitorSnapshot` pointer, byte capacity | Copy live kernel telemetry snapshot (CPU brand/cores/busy ticks, RAM/heap/ZRAM, GPU 3D, refresh Hz, and up to 32 tasks) |
| 0x111a | Operation (`1`=kill, `2`=pause, `3`=resume, `4`=sched policy), target ID | Control tasks or live `sched-ext` policy (`0`..`3`); `purple.monitor` only |
| 0x111b | Tick count (clamped `1..=100`) | Sleep the calling GUI task for `N` 100 Hz ticks without busy-yielding |

Preference keys are ASCII names up to 32 bytes and values are printable ASCII up to 64 bytes. The kernel stores them outside the signed component manifest in `/Users/<local-user>/desktop.prefs`. Only the trusted `purple.settings` app can write global preferences; all GUI apps can read them. If the system filesystem is mounted read-only, a setting remains active for the current boot and the write call reports session-only status. This API is the shared settings base for appearance, dock, display, accessibility, shortcuts, and future desktop controls.

Call `0x110a` is available to applications with the Shell capability (bit `0x04`). It accepts a command pointer, its byte length (up to 240 printable ASCII bytes), and a pointer to a writable 4096-byte output buffer. It returns the number of captured bytes or a negative errno. The kernel resolves each command through the authenticated command database and dispatches supported AegisShell builtins. The GUI shell supports help, navigation, text file reads, echo, and basic system status. The kernel supports up to four signed pipeline stages with supported stream commands. Output redirection with `>` and `>>` can replace or append to regular files in `/tmp/`. The kernel rejects input redirection, command chaining, background execution, and raw device reads.

Call `0x110b` takes a writable buffer pointer and its capacity, and returns the byte length of the current Shell prompt. It requires the Shell capability. Use a 96-byte buffer and refresh after each command to reflect changes to the working directory.

In Purple Terminal, `help` lists the signed commands available through the GUI shell. This includes directory listing, standalone text filters, file inspection, system diagnostics, and aliases from the signed database. The Shell capability keeps device reads, driver loading, reboot, and other administrative operations outside the GUI shell.

Calls 24, 39, 60 and 231 provide yield, process ID and termination. The startup record is eight little-endian u64 fields in header order and points to read-only resource and metadata bytes. A zero pointer and length indicate an empty section. Heap mappings round up to a page. The per-process limits are 512 regions and 256 MiB of address space. Backing pages come from available guest RAM. Mapped windows are kernel surfaces. The pixel source remains user-owned and the compositor copies it before returning.

The event record is four little-endian 32-bit words. The fields are kind, x, y and detail. Pointer events report signed client-relative x and y and the PS/2 button mask in detail. Key events place a cooked keyboard byte in x. Focus uses x=1 for gain and x=0 for loss. Resize uses width in x and height in y; query the current window size before submitting the next frame. The close request asks the app to close its window or exit, and has priority over queued input. Overflow indicates that older input was dropped. Motion with an identical button state may be coalesced.

ABI v1 enables the GUI and optional Console and Shell capabilities for system-installed clients, plus a Purple Files-only call for installing approved bundles into the current user's catalog. It has no general filesystem or network capability, IME, accessibility service, guest GPU API, or toolkit. Clipboard history reads are limited to the app that owns the focused window, and private text is rejected. Use the resource section for bundled assets and software-render content into the pixel buffer.

Native windows are opaque by default. A client can call `0x110c` before its first presentation to enable live acrylic: the compositor blurs and tints the scene below the client area, then alpha-composites an ARGB8888 frame. Transparent client pixels reveal the glass; fully opaque pixels retain normal app rendering. The C helper is `purple_gui_set_glass`.

Purple Files uses `0x1113` after the user chooses Install App from an
`.apapplication` file's context menu. The source must be inside the current
user's home. The kernel accepts only app IDs and Ed25519 publisher keys
authorized by the Creator-signed system trust policy, verifies the signed
bundle before copying it, and places it in a per-user catalog. Signed user bundles
are bounded by the kernel's 128 MiB bundle cap (`apapplication::MAX_BUNDLE_BYTES`),
not by the mounted volume size (the packer itself caps at 32 MiB). User-installed overrides and removals
never modify the signed system application files. There are no unsigned
exceptions: every bundled application must verify against the trust policy.
`0x1114` removes a per-user application selected from the account's `/A`
directory. It refuses to remove a running app and restores the system version
from the launcher when a per-user override is removed.

`0x1115` configures the per-profile desktop lock. On a profile's first boot, a
temporary `1234` PIN is installed; the desktop asks for it at login. Change it
from Settings → Account & Trust. A salted PBKDF2-HMAC-SHA256 verifier is stored in
a root-owned mode-0600 file under `/System/Configuration`; the PIN itself is never
stored. Updating it replaces the persisted verifier. Persistent writable storage
is required. CPUs with RDRAND use it for the salt; older CPUs use a weaker
timing-based fallback. This is not disk encryption. `Ctrl+Alt+L`
locks the desktop, and the configured PIN followed by Enter unlocks it.

`0x1118`–`0x111b` power **Purple Monitor** (`purple.monitor`), the native System Monitor & Task Manager (applications repo: `applications/purple-monitor/`). `0x1119` copies a `#[repr(C)]` `MonitorSnapshot` directly from the kernel (CPUID brand, P/E core topology, per-core non-idle busy ticks, PMM RAM, kernel heap, ZRAM compression savings, GPU 3D state, compositor refresh rate, and up to 32 `MonitorTaskEntry` records). `0x111a` is restricted to `purple.monitor` and dispatches `kill_native`, `suspend_task`, `resume_task`, and live `topology_sched::set_policy` updates (protecting the monitor itself and critical kernel tasks). `0x111b` lets GUI event loops sleep cleanly between frames instead of busy-yielding.

Later additions (2026-12): `0x111c` (`SYS_SPAWN_APP`) launches another catalog app by ID under the caller's verified capabilities; `0x111d` (`SYS_DNS_RESOLVE`) resolves a hostname via the kernel DNS client; `0x111e` (`SYS_HTTPS_ROOTS`) copies the AegisDetect-authenticated HTTPS roots bundle for TLS clients; `0x111f` (`SYS_ZYRIX_DISPATCH`) is the ZYRIX Package Center dispatch (ABI v1, ops 1–24, app-id gated to the future `zyrix` GUI — request/response formats in `docs/ZYRIX_FORMATS.md`). `0x1120` (`SYS_GLASSY_QUERY`) is the read-only Glassy Engine query: the caller passes a `{op, arg}` request plus a writable word buffer and receives capability, material-preset or profile data. It mutates no engine state and exposes no resources. Privileged console operations (`ring0:` cmd.dtbase targets, incl. `zyrix` mutations) are never resolved through the GUI shell path (`0x110a`); they stay on the local serial console per `AGENTS.md`.

## Command policy attributes (`/System/CLI/cmd.dtbase`)

The GUI shell carries no command-name lists. A signed record may include
`key=value` attribute lines after the standard `cat`/`target`/`desc`/`usage`
fields. `src/kernel/cmddb.rs` parses them into a bounded per-record policy blob
(`MAX_POLICY_LEN`) and the shell enforces them at runtime:

| Attribute | Meaning |
|---|---|
| `gui=1` | Command is available in Purple Terminal. |
| `gui_sudo=1` | Command is reachable through the development sudo bridge. |
| `gui_subs=a,b` | Allowed subcommands (absent = all; empty value = none). The empty subcommand is always allowed. |
| `gui_mode=minW-maxWxminH-maxHxalign` | Bounds for `video mode <w> <h>`. |
| `gui_file=first\|nonflag\|head\|second\|find` | Which argument is a file path for device-node checks. |
| `gui_op=mkdir\|rmdir\|touch\|write\|del\|copy\|move` | GUI filesystem operation bound to the record. |
| `gui_exec=<name>` | Execution name when it differs from the target suffix. |
| `gui_ro=verb[/alt\|alt]` | Subcommands allowed read-only (ZYRIX console). |

`scripts/generate_cmd_dtbase.py` is the only source of these attributes and
validates them against the kernel limits (policy length, total database size,
no spaces inside an entry). Restrictive attributes are emitted before
availability flags, so a truncated policy blob can only lose availability,
never a restriction. The database is Creator-signed; a modified database
without a valid signature is rejected at boot, so the kernel and
`build/cmd.dtbase` must ship from the same signed build.
