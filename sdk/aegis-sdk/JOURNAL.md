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
