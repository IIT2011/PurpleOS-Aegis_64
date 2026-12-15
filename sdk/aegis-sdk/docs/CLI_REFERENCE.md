# CLI reference — `aegis`

Global conventions: `aegis <command> [options]`. `--json` switches
supported commands to machine-readable output; `--dry-run` prints the
plan and modifies nothing; `--help`/`-h` works per-command
(`aegis <command> --help`); `--version` prints the CLI version.
Positional arguments come after the command (and subcommand for
`new`/`sdk`/`zyrix`). Exit codes: `0` ok, `1` failure, `2` usage error,
`3` unsupported/blocked capability, `4` missing environment dependency.

Environment: `AEGIS_SDK_ROOT` (SDK checkout), `PURPLE_OS_ROOT` (kernel
checkout for the canonical packer/builder).

## doctor — `aegis doctor [--json]`

Probes cargo/rustc, `x86_64-unknown-none` target, SDK root, linker
script, templates, kernel checkout, QEMU. `[ok]/[warn]/[miss]` lines with
remediation hints. Exit 4 when core components are missing.

## info — `aegis info [--json]`

Prints SDK version, target, GUI ABI, format versions (APAPP200 v2,
APDRV100 v3, driver ABI majors), channel and trust facts.

## new — project generation

```sh
aegis new app <name> [--template ui|console|network|minimal|zyrix]
                     [--dest DIR] [--id ID] [--version X.Y.Z] [--dry-run]
aegis new driver <name> [--dest DIR] [--version X.Y.Z] [--dry-run]
```

App ids derive from the name (`hello-world` → `hello.world`; must be
lowercase dotted segments, ≤21 bytes) unless `--id` is given. Templates
live in `SDK/templates/`; every template is generated-substituted and
build-tested (see `CAPABILITY_MATRIX.md` for the driver fixture caveat).

## build — `aegis build [--app DIR] [--target T] [--dry-run]`

Runs `cargo build --release --target x86_64-unknown-none` with the
Purple GUI `RUSTFLAGS` (linker script: project copy, else
`$PURPLE_OS_ROOT/sdk/gui/purple_gui.ld`, else SDK vendored copy).

## check — `aegis check [DIR] [--json]`

Validates `app.toml` (canonical id + 21-byte PurpleFS limit, text-field
sizes, capability parse mask 0x1F, today's grantable-envelope warning,
GUI geometry rule, priority) and layout (`Cargo.toml` required;
`build.sh`/`README.md` warnings). Exit 1 on errors.

## inspect — `aegis inspect <file> [--pubkey KEY] [--json]`

Format is detected by magic: `.apapplication` (APAPP200 fields, section
digests, optional Ed25519 verification against a 32-byte key file or
64-hex pubkey), `.apdrv` (header, sections, entries, imports,
relocations, unsigned-fixture detection), `APDRVGPU` bundles (both
members). Inspection is offline mirroring — kernel AegisDetect decides
on-target.

## package — signing bundles

```sh
aegis package --app DIR --apexec F --key SEED32 [--resources F] [--metadata F]
              [--out <id>.apapplication] [--dry-run] [--json]
aegis package --app DIR --apexec F --dev-key ...        # development only (warned)
aegis package --app DIR --elf F --key-pem PEM ...       # via $PURPLE_OS_ROOT packer
```

Output filename must equal `<app-id>.apapplication`. The result is
re-parsed and (APEXEC path) self-verified before being written.
`--dev-key` output is explicitly not production-loadable. Neither path
bypasses trust policy enrollment (kernel-side).

## test — `aegis test [--app DIR] [--dry-run]`

Runs host `cargo test`, plus a freestanding build check for target-only
projects. The two results are reported distinctly; freestanding apps
execute only on-target (signed image), never on the host.

## run — `aegis run <bundle> [--dry-run]`

Prints the on-target plan (signed UEFI disk + QEMU via the kernel repo)
and exits 3 unsupported on host; `--dry-run` prints the plan and exits 0.
There is deliberately no fake host runner.

## clean — `aegis clean [--app DIR] [--dry-run]`

`cargo clean` in the project plus removal of its `out/` directory.

## docs — `aegis docs [--open] [--json]`

Lists SDK documentation paths; `--open` also opens the SDK overview.

## zyrix — developer helpers (validation only)

```sh
aegis zyrix validate [--catalog F] [--json]     # channel/status/digest rules
aegis zyrix catalog <bundle> [--status unreleased|stable] [--confirm-signed]
aegis zyrix check-manifest <app.toml>           # reserved [zyrix] container syntax
```

No dependency resolution, installation, or transactions — those are the
kernel-side ZYRIX effort. `--status stable` without `--confirm-signed`
is refused.

## sdk — self-management

```sh
aegis sdk doctor | info        # aliases of the top-level commands
aegis sdk install [--dry-run]  # verify layout + setup next steps (no downloads)
aegis sdk update [--dry-run]   # guidance only; auto-update unsupported (exit 3)
```

## Command registry (sdkcmds.dtbase)

All commands above — plus aliases (`ver`, `pkg`) and multi-word
subcommands (`new app`, `zyrix catalog`, `sdk install`, …) — are
registered in `SDK/sdkcmds.dtbase`, in the same record format as the
kernel's `cmd.dtbase` (`[cmd:name]` + `cat/target/desc/usage`), with a
SHA-256 checksum header (SDK-local integrity; the on-target database
uses Creator RSA signing instead). The builtin table in
`SDK/tools/aegis/src/registry.rs` is the single source of truth.

```sh
aegis list [--category CLI]     # every registered command, grouped
aegis search <term>             # keyword search over the registry
aegis which <command>           # locate one command (exit 1 if absent)
aegis completions <bash|zsh|fish>
aegis cmd generate              # rewrite SDK/sdkcmds.dtbase from the registry
aegis cmd verify                # checksum + parity vs builtin table
aegis cmd info                  # registry/file status
aegis help [command]            # root or per-command help
aegis version                   # alias of --version (`ver` also works)
```

`aegis doctor` probes `sdkcmds.dtbase` presence ([warn] if missing;
run `aegis cmd generate`). Tests enforce that the on-disk file, its
checksum, and the builtin table never drift apart.

## compile — `aegis compile [--app DIR] [--run] [--bundle-only] [--key SEED|--dev-key] [--display D] [--memory M]`

Developer loop for the minimal dev OS (`SDK/devos/`, a feature-gated
kernel copy — production Purple OS untouched): build the app ELF,
convert to APEXEC (builtin, byte-identical to the kernel packer),
assemble the bundle (unsigned by default; `--dev-key`/`--key` sign),
embed it into the dev image, rebuild the dev kernel + signed dev image
(ephemeral dev Creator key), and optionally boot QEMU (`--run`).
In the dev OS, unsigned launches require a runtime `y` confirmation;
user installs are disabled and ZYRIX is offline-only. Full design and
safety limits: `DEV_OS.md`.
