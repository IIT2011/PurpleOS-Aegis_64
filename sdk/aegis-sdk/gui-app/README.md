# Purple Studio — SDK GUI (Windows-first build)

egui/eframe desktop app for the Aegis64/PurpleOS SDK:

- **Commands panel** — every command from `sdkcmds.dtbase`, grouped by category with live search filter; safe ones (doctor/info/list/cmd verify) run on click
- **Blank terminal (dtbase-attached)** — prompt with history (↑/↓), Tab completion from the registry, and registry-backed `help/list/search/which/clear/attach/detach`; anything else runs the real `aegis` binary with streamed output
- **IDE** — multi-file tabs (dirty markers, close buttons), syntax highlighting with line-number gutter, find/replace (count/first/all), save
- **Project panel** — browse native app sources
- **Actions** — Check / Build / Test / Compile→DevOS, all executed
  by the real `aegis` binary with streamed output
- **Inspector** — bundle/module summary (JSON via `aegis inspect`) and hexdump viewer panes
- **New App** — name + template picker creating projects via `aegis new`
- **Debugger-lite** — serial watchpoints (host-side log triggers; the guest
  has no debug stub yet) + quick-send buttons (`zyrix list`, `help`)
- **Dev OS live run** — Boot Dev OS (QEMU) with serial over a TCP socket:
  output streams into the Serial pane; the input box types into the dev
  OS live (`zyrix list`, `launch <id>`, then `y` at the prompt)

## Windows build (produced)

Prebuilt (in `dist/`): `purple-studio.exe` (GUI) + `aegis.exe` (CLI).
Cross-compiled from Linux with llvm-mingw (`x86_64-pc-windows-gnu`):

```sh
rustup target add x86_64-pc-windows-gnu
# llvm-mingw on PATH (clang + dlltool), plus stub libgcc.a /
# libgcc_eh.a (= libunwind.a copy) on the linker path:
RUSTFLAGS="-L /path/to/mingw-stubs" \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-clang \
cargo build --release --target x86_64-pc-windows-gnu
```

Notes: console-subsystem exe (a console window appears alongside on
Windows — cosmetic only). The GUI finds `aegis` via `$AEGIS_BIN`, a
sibling `aegis(.exe)` next to the GUI exe, or PATH — put `aegis.exe`
beside `purple-studio.exe` (as in `dist/`). SDK root discovery walks up
from the exe looking for `sdkcmds.dtbase` (or set `AEGIS_SDK_ROOT`).
QEMU boot needs the Dev OS image (`aegis compile` builds it) plus
QEMU/OVMF on the Windows machine.

## Linux build

```sh
cargo build --release   # needs x86_64-unknown-none etc. not required for GUI itself
./target/release/purple-studio
```

## Status (honest)

Compiles for Linux and Windows (verified here); **not runtime-tested on
Windows in this environment** (no Windows/Wine available) — first run on
Windows is the real GUI smoke test. QEMU serial-over-TCP path is
platform-neutral code but likewise only exercised on Linux so far.

## AI Assistant (panel, right side)

Three backends, switchable in the panel (your config/session/keys stay yours):

- **OpenCode CLI** (default): runs `opencode run <prompt>` (binary from
  `$STUDIO_OPENCODE_BIN` or PATH; optional `--model`). Detected-path
  status shown in the panel.
- **MCP server (stdio)**: configure any MCP server command line + tool
  name (default `chat`), press **Connect MCP** — the panel speaks
  JSON-RPC (`initialize`, `tools/list`, `tools/call`) and shows tools.
- **HTTP API**: OpenAI-compatible `POST {endpoint}/chat/completions` via
  system `curl`; key from `$OPENAI_API_KEY` env only (never stored in GUI).

Streaming replies land in chat; failures (missing binary/server) are
reported as system messages, never fabricated answers.

## Linux AppImage

`dist/PurpleStudio-aarch64.AppImage` (built with appimagetool):
contains `purple-studio` + `aegis` + `sdkcmds.dtbase` + templates/docs.
Needs standard glibc + X11/Wayland runtime libraries on the host for
window mode (screenshot mode works headless). Verified here via
`--appimage-extract-and-run` + `PURPLE_STUDIO_SCREENSHOT` (no FUSE).

Rebuild AppDir with appimagetool (aarch64) from the layout in
`dist/` sources: binaries in `usr/bin`, `sdkcmds.dtbase` at AppDir root
(`AEGIS_SDK_ROOT` is set by AppRun), desktop file + icon included.
