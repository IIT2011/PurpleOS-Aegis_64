# Purple OS SDK

The developer kit for building native Purple OS (Aegis64) applications
and drivers: Rust libraries, the `aegis` command-line tool, buildable
templates, and complete documentation. It mirrors the kernel's real
formats and ABIs — it invents no parallel interfaces and weakens no
security checks (AegisDetect in-kernel remains the trust authority).

## Quick start

```sh
rustup target add x86_64-unknown-none
cargo build -p aegis
export PATH="$PWD/target/debug:$PATH"
aegis doctor
aegis new app hello-world --template ui
cd hello-world && aegis build && aegis check .
```

Full walkthrough: [docs/GETTING_STARTED.md](docs/GETTING_STARTED.md).

## Components

| Component | Path | What it is |
|---|---|---|
| CLI | `tools/aegis` | `aegis doctor/info/new/build/check/inspect/package/test/run/clean/docs/zyrix/sdk` — see [docs/CLI_REFERENCE.md](docs/CLI_REFERENCE.md) |
| `apapplication` | `../libraries/apapplication` | APAPP200 parser/validator/signature verifier |
| `apdrv` | `../libraries/apdrv` | APDRV100 v3 parser/structural validator (GPU bundles included) |
| `purple-application-api` | `../libraries/purple-application-api` | GUI ABI v1 syscall bindings (window/console/DNS/lifecycle) |
| Templates | `templates/` | `app-minimal`, `app-console`, `app-ui`, `app-network`, `app-zyrix`, `driver-minimal` — all build-tested (driver is fixture-labelled, see matrix) |
| Starter | `examples/hello-purple` | Minimal official GUI starter application |
| Vendored refs | `gui/inter.rs`, `examples/purple_gui.h` | Copies of kernel-tree SDK files (kernel copies canonical) |

Non-SDK paths you'll use with it: `../build/common/purple_gui.ld`
(linker script), `../build/packaging/ap-pack` (earlier pack/validate
tool; `aegis` supersedes its workflow), `../application-format/`
(format summary + `app.toml` schema).

## Documentation

- [Architecture inventory](docs/ARCHITECTURE_INVENTORY.md) — audited platform truth: stable vs partial vs absent
- [Getting started](docs/GETTING_STARTED.md) — install → first app → first driver
- [CLI reference](docs/CLI_REFERENCE.md)
- [Purple OS and the ABI](docs/PURPLE_OS_AND_ABI.md) — syscalls, memory/process model, what exists / what doesn't
- [Application format](docs/APPLICATION_FORMAT.md) — `.apapplication`/APEXEC, signing, manifests
- [Driver development](docs/DRIVER_DEVELOPMENT.md) — `.apdrv` contract, lifecycle, fixture limits
- [Security and trust](docs/SECURITY_AND_TRUST.md)
- [Troubleshooting](docs/TROUBLESHOOTING.md) · [Glossary](docs/GLOSSARY.md)
- [Capability matrix](docs/CAPABILITY_MATRIX.md) — complete/partial/blocked, plainly
- [Journal](JOURNAL.md) — development checkpoints and test results

Canonical kernel specs live in PurpleOS-Aegis_64 (`docs/` there);
this SDK's docs summarize and link them rather than forking formats.

## Honest limits (see the matrix for detail)

- On-target execution needs a Creator-signed image (kernel flow);
  the SDK proves build/format/signature offline and says so.
- ZYRIX itself (resolution/install/transactions) is a kernel-side
  effort by another agent — the SDK only validates manifests/catalogs.
- Rust→APDRV relocatable packaging does not exist upstream yet; the
  driver template is fixture-labelled experimental.
- GUI-ABI apps have no general filesystem/socket APIs (DNS only).
