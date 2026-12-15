# Getting started

From a fresh checkout to a validated, packaged Purple OS application.

## 1. Install / verify the SDK

Requirements: Rust (stable, via rustup), `x86_64-unknown-none` target,
and this repository. Optional but useful: a PurpleOS-Aegis_64 kernel
checkout (canonical ELF→APEXEC packer), `openssl`, QEMU.

```sh
rustup target add x86_64-unknown-none
cargo build -p aegis            # builds target/debug/aegis (+ host tools)
export PATH="$PWD/target/debug:$PATH"
aegis doctor                    # environment diagnostics ([miss]/[warn] explained)
aegis sdk install               # verify SDK layout + next steps (no downloads)
```

`aegis doctor` exit code 4 means core components (cargo/rustc/SDK root)
are missing; `[warn]` items limit optional workflows (kernel packer,
QEMU) only. There is no binary installer yet — the SDK is used from this
checkout (`AEGIS_SDK_ROOT` can point `aegis` at it from anywhere).

## 2. Create your first application

```sh
aegis new app hello-world --template ui     # also: minimal | console | network | zyrix
cd hello-world
aegis check .                               # manifest + layout validation
aegis build                                 # freestanding ELF (x86_64-unknown-none)
```

Understand the generated project:

- `src/main.rs` — the whole app. `_start` is the entrypoint (no libc);
  use `purple-application-api` for syscalls, never raw numbers in new
  code (literals appear only in that library, mirroring the kernel ABI).
- `app.toml` — bundle identity: id, version, requested capabilities,
  initial window size. Requests are **not** grants; kernel policy
  (Creator-signed trust policy + AegisDetect) decides at install/launch.
- `Cargo.toml` — path dependency on the SDK's
  `purple-application-api`; `[workspace]` keeps the project standalone.
- `build.sh` — direct cargo equivalent of `aegis build`.
- `purple_gui.ld` — linker script (app base `0x8000_0000_0000`).

## 3. Validate and package

```sh
# Option A (canonical): ELF -> APEXEC -> signed bundle via kernel packer
PURPLE_OS_ROOT=/path/to/PurpleOS-Aegis_64 aegis package --app . \
  --elf target/x86_64-unknown-none/release/hello-world \
  --key-pem /path/to/publisher.pem --out hello.world.apapplication

# Option B: pack from an APEXEC payload with a development key (local only)
aegis package --app . --apexec <file.apexec> --dev-key --out hello.world.apapplication

aegis inspect hello.world.apapplication     # structure, digests, signature check
aegis zyrix catalog hello.world.apapplication --status unreleased
```

`--dev-key` bundles are for offline round-trips; the kernel will not
load them under production policy. A loadable bundle needs an owner
publisher key enrolled in the signed trust policy and a rebuilt OS
image — see `SECURITY_AND_TRUST.md`. The SDK never fakes that step.

## 4. Test

```sh
aegis test --app .    # host cargo test + freestanding build check (reported distinctly)
```

Freestanding apps cannot execute on the host. On-target execution needs
the kernel's signed-UEFI/QEMU flow; `aegis run` prints that plan and
exits 3 (unsupported on host) instead of pretending.

## 5. First driver (fixture mode — read the limits)

```sh
aegis new driver hello-driver
cd hello-driver
bash build.sh         # stage 1: Rust source compiles; stage 2 (needs
                      # PURPLE_OS_ROOT): kernel-builder fixture .apdrv files
aegis inspect out/cpu.apdrv
```

Understand the limit before proceeding: stage 2 packages the kernel
builder's hand-assembled **fixture** entrypoints, not your Rust code
(no Rust→APDRV pipeline exists upstream yet). Your Rust entrypoints in
`src/lib.rs` define the ABI surface to implement against. Full contract:
`DRIVER_DEVELOPMENT.md`. Unsigned fixtures are inspection-only; the
kernel requires a Creator RSA signature.

## Next steps

- `CLI_REFERENCE.md` — every command, flags, exit codes.
- `PURPLE_OS_AND_ABI.md` — what the platform actually offers an app.
- `CAPABILITY_MATRIX.md` — implemented vs partial vs blocked, plainly.
