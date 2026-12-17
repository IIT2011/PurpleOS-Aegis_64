# SDK development journal

Durable checkpoint for the overnight Agent-1 (SDK) mission. Update after
every milestone. Resume rule: re-verify paths below against the tree
before trusting them.

## Architecture (verified by audit, 2026-12)

- Kernel (`PurpleOS-Aegis_64`): single-crate `aegis64`, stable Rust,
  `x86_64-unknown-none`. GUI ABI v1 syscalls `0x1100..0x111E`; userspace
  POSIX table in `docs/AEGIS64_USERSPACE_ABI.md`.
- `.apapplication`: APAPP200 v2 binary (336 B manifest, Ed25519-signed) —
  preserved here via `libraries/apapplication` + `ap-pack`. APEXEC
  conversion canonical in kernel `scripts/package_gui_app.py`.
- `.apdrv`: APDRV100 v3, 240 B header, imports (40 B) / relocs (20 B),
  entries init/fini/probe/ioctl, CRC-32 trailer payload + 512-hex
  RSA-2048 signature verified by AegisDetect `verify_driver`. Loader
  (`src/kernel/apdrv.rs:load_binary`): magic/version/type/header-size,
  ABI major (`reserved` low16; 0 legacy or 2), caps subset of
  `APDRV_CAPS_SUPPORTED`, signature, CRC, section bounds + overlap checks,
  entrypoints within `.text`, `ENFORCE_WX` flag required.
  **Builder reality:** `scripts/build_apdrv.py` emits hand-assembled
  fixture entrypoints (init/fini/probe/ioctl stubs) for a fixed module
  set; its own docstring says they are *not* production hardware drivers.
  No standalone Rust-object → APDRV relocatable builder exists upstream.
  Real hardware support is largely compiled into the kernel image. SDK
  driver template is therefore labelled fixture/simulation mode (see
  capability matrix); a Rust-object pipeline is documented as blocked.
- ZYRIX: kernel-side effort by another agent. SDK provides only
  manifest/catalog/package *validation helpers*; no resolver/installer.
  (Earlier owner instruction "leave ZYRIX alone" still honoured for the
  package manager itself.)
- AegisDetect (kernel) remains sole trust authority. SDK tooling mirrors
  structural/signature checks; never grants trust.

## Completed (before this mission)

- Monorepo established PRIVATE, `main`, single `stable` channel; pushed
  3 commits (`23c9b66`, `e5a3145`, `3f1fa8e`). Local-only ahead commit
  `4d73442` adds `.github/workflows` (unpushed: token lacks `workflow`
  scope — owner action pending, see ../README.md CI section).
- `libraries/apapplication` 0.1.0 (9 tests), `purple-application-api`
  0.1.0 (4 tests), `ap-pack` 0.1.0, starter `hello-purple`, 4 integrated
  apps build freestanding; LICENSE/README rewritten (uncommitted).
- Kernel history locally rewritten to remove Codex author (unpushed, per
  owner choice) — not SDK scope, noted for coordination only.

## Completed this mission (checkpoint: SDK functional, uncommitted)

- [x] `libraries/apdrv` 0.1.0 — APDRV/GPU parser mirroring loader checks;
      8 unit tests; parses real kernel-built modules (e1000 et al.).
- [x] `SDK/tools/aegis` 0.1.0 CLI — doctor/info/new/build/check/inspect/
      package/test/run/clean/docs/zyrix/sdk; exit codes 0-4; --json/--dry-run.
      2 unit tests + extensive manual smoke (help, doctor, inspect real
      .apdrv/.apapplication, run exit-3, zyrix validate/catalog).
- [x] Templates app-minimal/console/ui/network/zyrix — generated via
      `aegis new`, built for x86_64-unknown-none, `aegis check` OK (E2E in
      /tmp/opencode/sdk-e2e). driver-minimal — stage-1 Rust compile +
      stage-2 kernel-builder fixtures + inspect (Experimental label).
- [x] `purple-application-api` additions: console_write (0x1107 gated),
      dns_resolve (0x111D, kernel-verified contract), exit_process,
      format_ipv4; 5 tests total in crate.
- [x] Docs: ARCHITECTURE_INVENTORY, GETTING_STARTED, CLI_REFERENCE,
      PURPLE_OS_AND_ABI, APPLICATION_FORMAT, DRIVER_DEVELOPMENT,
      SECURITY_AND_TRUST, TROUBLESHOOTING, GLOSSARY, CAPABILITY_MATRIX;
      SDK/README rewritten.
- [x] E2E walkthroughs executed: template gen→build→check→package
      (--apexec dev-key AND canonical --elf/--key-pem via $PURPLE_OS_ROOT)
      →inspect→zyrix catalog; driver fixture build→inspect.
- [x] Workspace regression: `cargo test` 24 passed (9+8+5+2), clippy
      -D warnings clean (5 host crates), fmt clean (scoped).
- [x] CI: fmt/clippy scopes widened; new `sdk-templates` matrix job
      (YAML not yet run on GitHub — workflow-scope blocker unchanged).

## Remaining / next actions (priority order)

1. Owner: grant `workflow` scope, push workflows+SDK, first CI run.
2. Kernel-side (other agents): ZYRIX schema publication; Rust→APDRV
   relocatable builder; driver IRQ/DMA ABI publication.
3. SDK follow-ups: `aegis run` QEMU signed-image automation once a
   test-signing policy exists (never a bypass); shared UI crate
   extraction when per-app builds allow; `cargo audit` gating in CI.

## Known blockers (documented, not faked)

- Rust-object → APDRV relocatable packaging: no upstream pipeline.
- On-target app/driver execution tests need signed UEFI disk (Creator key);
  QEMU exists locally but SDK E2E covers build/format/validate only.
- ZYRIX schema/operations owned by kernel-side agent.
- App filesystem/network capabilities in GUI ABI v1: no general FS or
  network capability (documented upstream); templates state limits.
- CI not yet run on GitHub (workflow scope pending).

## Constraints in force

**RULE (owner, 2026-12-15): Never commit or push until the owner
explicitly says to.** This overrides any earlier mission text implying
commits may be made. All work stays in the working tree; `git commit` /
`git push` require a fresh, explicit owner instruction in the current
conversation. No kernel edits. No Agent-2 sandbox / Agent-3 harness
edits. Working tree only.

## Checkpoint: CLI expansion + sdkcmds.dtbase (2026-12-15)

- Added `registry.rs` (31 entries incl. aliases/multi-word subcommands,
  kernel field limits) + `cmd_cmds.rs` (list/search/which/help/version/
  completions/cmd generate|verify|info); `pkg`/`ver` aliases wired.
- Generated `SDK/sdkcmds.dtbase` (31 commands, checksum verified,
  `aegis cmd verify` OK, parity test in `cargo test -p aegis`: 7 passed).
- `aegis doctor` now probes the registry file.
- Docs updated (CLI_REFERENCE registry section, capability matrix).
- Still uncommitted (owner rule: no commit/push until told).

## Checkpoint: dev OS + aegis compile (2026-12-15)

- Copied kernel `src/` (+boot, linker, assets subset, build scripts)
  into `SDK/devos/` (standalone workspace, gitignored artifacts).
  All changes behind new `dev-os` cargo feature in the copy only.
- Implemented: embedded dev-apps registry, runtime confirmation prompt
  for unsigned launches (owner-selected design; ceilings intact),
  install/remove `-EPERM`, offline `zyrix` shell builtin, 20-min
  session limit, dev banner, synthetic direct-boot info (fallback).
- `aegis compile`: freestanding build -> builtin APEXEC converter
  (byte-identical to kernel Python, SHA-256 compared) -> unsigned/dev
  bundle -> embed -> dev kernel+UEFI image rebuild (ephemeral key,
  modulus sync) -> optional QEMU boot.
- PROVEN in QEMU: boot to shell, `zyrix list/install`, prompt launch,
  app serial output observed. Docs: SDK/docs/DEV_OS.md (+matrix/cli).
- Pristine state restored for checked-in files (empty generated
  registry, production modulus in copy's creator.rs); test bundles
  removed from devapps/. Still uncommitted (owner rule).

## Checkpoint: Purple Studio GUI (Windows-first) — 2026-12-15

- SDK folder moved to Termux home: /root/termux/SDK (symlink back in repo).
- New crate SDK/gui-app (purple-studio, eframe/egui): dtbase-driven
  command sidebar, project browser+editor, aegis action runner with
  streamed output, QEMU Dev OS boot with live serial (TCP socket).
- Linux build OK. Windows cross-build OK via llvm-mingw
  (x86_64-pc-windows-gnu): dist/purple-studio.exe (12.4MB) +
  dist/aegis.exe (1.6MB); libgcc_eh stub = libunwind.a copy workaround.
- NOT runtime-tested on Windows (no Wine/Windows here) — compile-verified only.
- Still uncommitted (owner rule).

## Checkpoint: 2-hour SDK sprint — GUI+CUI feature completion (2026-12-15)

CUI (aegis): build/compile `--features` passthrough (fixed dry-run
display), `inspect --hexdump N`; registry usage updated, dtbase
regenerated (32 cmds, checksum OK). Workspace tests 31 pass.

GUI (purple-studio): multi-tab IDE with syntax highlighting + line
numbers + find/replace; blank dtbase-attached terminal (history, Tab
completion, registry builtins, external aegis execution) in the SDK
commands panel; inspector pane (summary JSON + hexdump routed from
real aegis output); New App creator; serial watchpoints + quick-send;
de-hardcoding (dynamic serial port, depth-agnostic aegis discovery,
env OVMF/screenshot size, no absolute fallbacks); 9 GUI tests pass
(6 terminal-flow tests added). Screenshots regenerated offscreen;
Windows exe rebuilt. Still uncommitted (owner rule).

## Checkpoint: AI assistant + AppImage (2026-12-15)

- AI Assistant panel: OpenCode CLI subprocess (opencode run, --model),
  MCP stdio client (initialize/tools/list/tools/call, live echo-server
  round-trip test), HTTP OpenAI-compatible via curl (key from env only).
  GUI tests now 12 pass (incl. MCP live test + HTTP parse tests).
- Linux AppImage: PurpleStudio-aarch64.AppImage (4.4 MB) via
  appimagetool aarch64; AppDir bundles studio+aegis+dtbase+templates+
  docs, AppRun sets AEGIS_SDK_ROOT. Verified with
  --appimage-extract-and-run + screenshot mode (no FUSE/display).
- Still uncommitted (owner rule). Windows runtime still untested.

## Checkpoint: live code editing in IDE (2026-12-15)

- Project watcher thread (500ms poll, skips target/.git/out): external
  edits reload open clean tabs live; dirty tabs keep edits + conflict
  banner (Reload from disk / Keep mine); deletions mark tabs; tree
  auto-refreshes. Screenshot-seeded demo proves it (external EDITED
  EXTERNALLY lines appear in open demo.rs tab mid-capture).
- Watcher unit tests (snapshot diff + live thread report): pass.
- GUI tests now 14 pass. Windows exe rebuilt. Still uncommitted.
- Known limit: cursor position resets on live reload of clean tabs
  (egui TextEdit state not preserved across wholesale text swap).

## Checkpoint: guided OpenCode pairing (2026-12-15)

- AI panel now shows 4 live steps (binary auto-checked at startup via
  `opencode --version`, auth via `opencode auth list` stored-provider
  predicate, optional model, STUDIO_OK test prompt) with Check/Test
  buttons + Paired banner. Predicates unit-tested. Docs: PAIRING_OPENCODE.md.
- Still uncommitted (owner rule).

## Checkpoint: gui-app audit + native dialogs + x86_64 AppImage (2026-12-15)

- Bug audit of `gui-app/src` (~4.3k lines) + fixes: highlight tokenizer
  rewritten char-safe (byte slicing panicked on non-ASCII; duplicate
  `break;` warning gone); `find_aegis` now probes release + triple-dir
  layouts (was PATH-fallback bare `aegis`); QEMU stderr drained (piped-
  but-unread pipe could stall boot); close-tab index shift; output-exit
  race (collectors now finalize after a drain grace period); editor no
  longer clones the whole file twice per frame; scroll areas use
  stick-to-bottom + height fractions (fixed max-heights removed);
  default project + screenshot seed bundle found dynamically (both
  broke in the relocation); dtbase CRLF checksum; MCP surrogate-pair
  decoding; shell-word quoting for terminal/MCP command lines.
- Native pickers (`src/dialog.rs`): XDG portal FileChooser via an
  embedded Python/Gio client that holds the D-Bus connection for the
  request lifetime (one-shot `gdbus call` gets its request cancelled
  on disconnect — verified live against the KDE backend: handle
  acquired, dialog stayed open), then kdialog/zenity/qarma, then a
  built-in egui browser listing real files. `purple-studio
  --pick-folder/--pick-file` CLI probe (exit 0/1/2).
- Dynamic settings (`src/config.rs`): persisted window size/presets/
  fullscreen/maximized/zoom, QEMU display+memory auto-detection
  (`-display help`, `/proc/meminfo`), project dir, AI defaults, log
  caps — ⚙ Window panel (Ctrl+,), Ctrl+O opens the folder dialog.
  Collapsible project tree; log buffers are capped VecDeques.
- Relocation fixes in `tools/aegis` (from the AppImage work): templates/
  dtbase lookup accepts both `templates/` and `SDK/templates` layouts;
  `aegis new` destination dir creation. 9/9 CLI tests, 28/28 GUI tests.
- `dist/PurpleStudio-x86_64.AppImage` rebuilt with the new Studio
  (4.5 MB): verified ELF x86-64, headless screenshot runs (normal +
  browser + settings demos), bundled `aegis doctor/new/check/build`
  loop inside the AppDir layout.
- Portal dialog follow-ups (owner-reported): pygobject signal callback
  arity (6-arg callback vs 7 delivered) hung the picker_thread after
  Cancel — callback is now variadic + exception-proof, subscribe with
  sender=None; picking a folder reported "cancelled" because
  `params.unpack()` already yields native values and the old code called
  `.unpack()` again on the `uris` list (reproduced with a fake frontend
  SUCCESS response). Fixed extraction for native-or-Variant shapes,
  `current_folder` fallback for directory mode, response code 2 now
  falls through to the next backend instead of reporting cancel.
  GUI recovers from stuck pickers (disconnected channel clears state;
  stale >2 s pending dialog force-resets on reopen).
- QA batch: insp/new-app collector flags only armed on successful
  spawn; AI busy checked before consuming input; MCP send failure and
  HTTP temp cleanup; dirty-tab close confirmation; manual window
  resize tracked into persisted settings; tree/watcher entry caps
  (huge folders), 2 MB editor open cap, atomic saves, O(n²) highlight
  allocation removed, browser dotfile hiding + symlink dirs, no
  `opencode --version` spawn in tests. AppImage repacked (atomic
  replace while user's instance ran).
- Owner-reported: `aegis compile` inside the AppImage failed with
  "dev OS copy not found at /tmp/.mount_…/devos" (exit 4) — the
  AppImage never bundled `devos/`, and a mount is read-only anyway.
  Fix: `aegis` resolves devos via $AEGIS_DEVOS_DIR /
  $PURPLE_STUDIO_SDK_ROOT / SDK root / ancestors / ~/Projects globs
  (`find_devos_source`), copies read-only sources to a writable cache
  (`~/.cache/purple-studio/devos`, owner-write restored on copied
  files; dry-run never copies), doctor probes it; Studio's Boot uses
  the same candidate locations for `dev-uefi.img`. AppImage now
  bundles `devos/` (6.3 MB). Verified end-to-end: read-only bundled
  devos → cache copy → kernel rebuild → 256 MiB dev-uefi.img;
  host-checkout bundle-only path unchanged. CLI tests 12, GUI 29.
- Owner QA round: screen-fill after QEMU close (zoom-to-fit +
  maximized-size persistence — auto display is now embedded, WM
  maximized sizes no longer synced into settings); compile is now
  staged-by-default (`--embed` legacy): staged bundles are not
  registered/launchable until `zyrix install <id>` (single-id
  register; boot merge only under DEV_APPS_PREINSTALLED). Dev-os
  unsigned launches no longer prompt (60 s serial spin made GUI
  launches look frozen) — allowed + logged, ceilings stay. First-run
  PIN enrollment skipped in dev-os and KDF rounds 100k→100 (100k
  HMAC rounds in emulation read as a hang). Permanent draw-only
  watermark pill bottom-right in compositor + lock screen
  (dev-os only, no hit-test). Studio embeds the QEMU display in its
  own Dev OS tab via QMP screendump/`input-send-event` (this QEMU
  build has no VNC server — verified); egui Key->qcode mapping fixed
  (Equals/OpenBracket real variants; binding-pattern bug). Live
  harness vs staged purple-files image: PIN skipped → list
  [available] → launch rejected → install → launch 0.1 s → watermark
  pixels present. CLI 14, GUI 31 tests.
- Owner-reported: Compile on purple-files failed locating the built
  ELF at `<app>/target/...` (workspace members build into the
  workspace-root target). `aegis compile` now locates the ELF via
  `cargo metadata` target_directory + ancestor/env fallbacks
  (profile-major); `aegis build` prints the real output dir. Verified
  host bundle-only and full AppImage-flow compile of purple-files.
  CLI tests 14.
- Owner-reported: window/display auto-resize (“fills my screen,
  won’t resize back” + tiny guest image with consoles swallowing the
  center). No auto-resize anywhere now: size-sync tracking removed,
  startup size forced once (unmaximize + configured InnerSize, no
  persisted-maximized restore), guest display native 1:1 in a scroll
  area (Fit is opt-in), consoles panel capped at 45% screen height,
  legacy gtk,zoom-to-fit config values migrate to embedded. GUI
  tests 31 (+1 ignored live QMP test, run green once).
- Owner follow-up: circled consoles panel still auto-fit (grew to
  its 45% cap on log volume, squeezing the display). Panel is now
  exact_height(240), non-resizable — content can never change it.
  Startup size enforcement retries unmaximize+InnerSize until the
  WM cooperates (~3 s budget), then never touches the window again.
- Owner QA: embedded-display keyboard input never reached the guest
  (egui resp.has_focus() on a click/drag sense widget never engages)
  — replaced with explicit display_focused tracking (press inside
  focuses, outside/Esc releases, violet border shows state).
  Consoles panel: user-drag resizable again (default 240, min 120,
  max 60% screen) but scroll areas capped at the panel's current
  inner height so content can't grow it; Output toggle button +
  persisted show_consoles setting hide/show the panel.
- Owner QA: embedded input still dead — QMP schema on this QEMU
  rejects "mouse-move", "rel-mouse" AND "abs-mouse" tags (verified:
  GenericError per event, silently swallowed before now). Mouse
  motion goes via HMP `mouse_move` (proven: cursor moves, logo click
  logs), buttons via HMP `mouse_button` mask (wheel stays QMP `btn`,
  accepted), QMP errors now surface in the output pane (first 3).
  Focus-gain slam-to-origin syncs relative cursor. Also: dev builds
  now bake in exactly one preinstalled app — `terminal` (per-entry
  registry flags; compiled app staged unless --embed). Live harness:
  terminal [registered] at boot + launchable, purple.files staged →
  rejected → install → launched; watermark present.
- QMP I/O lag pass: split QMP into writer thread (input sent
  immediately, mouse bursts coalesced, HMP mouse_button mask) +
  reader thread (id-routed responses, screendump only while display
  visible at 100 ms, first QMP errors surfaced); UI clones
  framebuffer pixels only on version change (was: full 3 MB clone
  every frame). `aegis compile` reuses the writable devos cache
  copy when a content stamp matches (repeat compiles incremental
  instead of recopy+full rebuild); compile --run OVMF vars unique
  per boot. Live QMP test green (first frame <1 s); GUI 33, CLI 16.
- Dev OS desktop redesign (devos copy only): top-bar Debug/Help pill
  buttons; Help panel with 7 bundled documentation pages (getting
  started, zyrix install, shell/serial, shortcuts, building apps,
  debugger, troubleshooting); inbuilt Debugger panel (live kernel
  task snapshot, select + Kill/Suspend/Resume with kernel guards,
  watchpoint filter typing, kernel-event tail). Panel glide upgraded
  to a 44px EaseOutBack spring (reduced-motion snaps instantly) and
  anim resets only on panel-kind change (fixes launcher/filter
  typing jitter). Verified live in QEMU via QMP clicks: Help list,
  Debugger tasks, filter typing, FS_WRITE event in tail, watermark.
- Still uncommitted (owner rule).
- UI redesign around the crystal-P logo (pink→cyan neon on near-black):
  logo processed to `gui-app/assets/logo.png` (1024px, luminance-keyed
  alpha) embedded via include_bytes; cinematic splash (fade/scale/
  breathing halo/gradient progress, 2.4 s, click-or-key skip,
  PURPLE_STUDIO_NO_SPLASH / screenshot-mode bypass, FORCE_SPLASH for
  captures); neon theme (selection pink, hyperlink cyan, floating
  scrollbars, rounder widgets, roomier spacing); logo thumbnail +
  two-tone wordmark in top bar; status dot pulses while QEMU runs.
  Layout/workflows unchanged. AppImage icon replaced with logo.
- Still uncommitted (owner rule).


## Checkpoint: QUIC/HTTP-3, TLS 1.2 AES-GCM, dual-stack IPv6 (2026-12-16)

- `purple-net`: QUIC v1 client (`net/quic.rs`), TLS 1.3 for QUIC
  (`net/quic_tls.rs`, transport-parameters extension, `h3` ALPN, no
  record layer), HTTP/3 + QPACK (`http3/`, static table generated from
  RFC 9204). AES-128/256 + CTR + GCM (`crypto/aes.rs`) and HMAC-SHA384
  (`net/sha512.rs`) back the TLS 1.2 AES-GCM suites.
- Verified: 84 tests green; TLS 1.2 with six AEAD suites against real
  OpenSSL; QUIC/H3 against a local quinn/h3 server (200 KB echo) and
  against cloudflare-quic.com over the internet.
- SDK: `purple-application-api::net` socket bindings (IPv4/IPv6,
  dual-stack) + `CAP_NETWORK` (0x08); kernel maps it to
  `PURPLE_CAP_RAW_NET` and gates Ring 3 `socket(2)`.
- Ring 3 network service `netd` (`examples/netd`) built, packaged with
  a minted publisher key + Creator-signed trust policy, and launched in
  QEMU: it binds 127.0.0.1:7777 and answers `netget` requests from the
  shell (round trip verified with the local status endpoint). Real
  in-guest HTTPS is blocked by the QEMU NIC receiving nothing (RX=0).
- Kernel SMP scheduler race fixed (`src/kernel/task.rs`): a sleeping
  task could be resumed on another CPU while still executing. No panics
  in 11 runs after the fix; one intermittent stall remains open.
- Still uncommitted (owner rule).
