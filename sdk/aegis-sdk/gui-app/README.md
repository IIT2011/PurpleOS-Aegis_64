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

`dist/PurpleStudio-aarch64.AppImage` and `dist/PurpleStudio-x86_64.AppImage`
(built with appimagetool): contain `purple-studio` + `aegis` +
`sdkcmds.dtbase` + templates/docs + `libraries/` + `build/common`
(the SDK-root markers the bundled `aegis` needs to resolve its root
inside the mount). Needs standard glibc + X11/Wayland runtime libraries
on the host for window mode (screenshot mode works headless). Verified
here via `--appimage-extract-and-run` + `PURPLE_STUDIO_SCREENSHOT`
(no FUSE).

Rebuild with appimagetool for your arch (`ARCH=x86_64` for the runtime):
binaries in `usr/bin`, `sdkcmds.dtbase` at AppDir root (`AEGIS_SDK_ROOT`
is set by AppRun), desktop file + icon included. Note the mount is
read-only: Dev OS *compile* (which writes into `<sdk>/devos/`) needs a
real writable SDK checkout; browsing/check/build/package work from the
AppImage. Override the cargo pin in `sdk/aegis-sdk/.cargo/config.toml`
(which defaults to aarch64) with an explicit `--target`:

```sh
cargo build --release --target x86_64-unknown-linux-gnu \
  --manifest-path sdk/aegis-sdk/gui-app/Cargo.toml
cargo build --release --target x86_64-unknown-linux-gnu \
  --manifest-path sdk/aegis-sdk/tools/aegis/Cargo.toml
```

## Native dialogs, settings, dynamic defaults

- **Folder/file pickers** (`Browse…` buttons, `Ctrl+O`): XDG portal
  FileChooser first — the KDE dialog on Plasma/Wayland — driven by a
  small embedded Python/Gio helper that holds the D-Bus connection for
  the request's lifetime (`src/dialog.rs`); then `kdialog`, `zenity`/
  `qarma`; finally a built-in egui browser listing the real files.
  `$PURPLE_STUDIO_DIALOG` overrides with a custom program (initial path
  as arg, chosen path on stdout). CLI probe: `purple-studio
  --pick-folder [dir]` / `--pick-file [path]` (exit 0/1/2).
- **⚙ Window settings** (`Ctrl+,`): window size (typed/drag/presets),
  fullscreen, maximized, UI zoom, QEMU display/memory with
  auto-detection (installed QEMU backends via `-display help`, RAM via
  `/proc/meminfo`), log caps. Persisted to
  `$XDG_CONFIG_HOME/purple-studio/config.txt` (`$PURPLE_STUDIO_CONFIG`
  overrides) and restored on launch; `PURPLE_STUDIO_WIDTH`/`_HEIGHT`
  override for one run.
- **Embedded Dev OS display:** Boot Dev OS renders the guest inside
  Studio's *Dev OS display* tab via QMP screendump polling +
  `input-send-event` keyboard/mouse forwarding (this QEMU build has
  no VNC server). Serial stays live in parallel for
  `zyrix list → zyrix install <id> → launch <id>`. Typing a backend
  like `gtk` in the display field restores a detached QEMU window.
  The AppImage bundles `devos/`; read-only copies are cached to
  `~/.cache/purple-studio/devos` on first compile.
- **No hardcoded machine facts:** SDK/apps locations, the `aegis`
  binary (debug+release, triple layouts), OVMF firmware, QEMU display
  backends and RAM are all discovered at runtime.
