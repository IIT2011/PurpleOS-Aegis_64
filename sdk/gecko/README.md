# Aegis64 Gecko Build Scaffold

This directory holds the build-system glue for porting official Firefox 162.0 to
PurpleOS/Aegis64. The Gecko tree itself stays unmodified except for the patches
in `patches/`, which `apply-patches.sh` applies.

- `patches/`: numbered divergences from the Mozilla source archive.
- `toolchain/aegis64-clang{,++}`: rewrite `--target=x86_64-aegis64` to the LLVM
  `x86_64-unknown-linux-gnu` target (the bare-metal `none` target maps its
  linker to `false`), and define `__aegis64__`. The Rust target keeps the
  Aegis64 name. A real Aegis64 sysroot must be supplied with `--sysroot` before
  any link probe can succeed.
- `target/x86_64-aegis64.json`: Rust target spec; exported through
  `RUST_TARGET_PATH` so `--target=x86_64-aegis64` resolves by name.
- `mozconfig.aegis64.in`: template; `@ROOT@` is substituted at probe time.
- `probe-configure.sh`: applies patches, generates the mozconfig, and runs
  `./mach configure`, logging to `probe-configure.log`.
- `probes/`: minimal target-side compile tests for the sysroot.

Typical use:

```sh
sdk/gecko/probe-configure.sh
```
