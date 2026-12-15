# Minimal driver template (APDRV)

A starting point for Purple OS kernel-module development: Rust
entrypoint source implementing the APDRV lifecycle, plus the honest
packaging story.

## The APDRV contract (verified in-kernel)

- File: `APDRV100` v3, 240-byte header, import table (kernel symbols),
  relocation table, page-aligned W^X sections, CRC-32, 512-hex RSA-2048
  signature trailer verified by AegisDetect before load.
- Entrypoints (header offsets into `.text`, `0xFFFFFFFF` = absent):
  `init`, `fini`, `probe(vendor, device) -> 0 binds`, `ioctl(cmd, arg)`.
- ABI declaration: header `reserved` low 16 bits = major (0 legacy
  fixture, 2 current), high 16 bits = capability mask (DMA-coherent,
  PCI, MMIO, net exports). Unknown majors/caps are rejected.
- PCI matching: header vendor/device (`0xFFFF` = wildcard); auto-probe
  modules are called per discovered device and bind on probe success.
- Re-loading an already-loaded module name is idempotent in the loader
  (returns the existing slot) — there is no general unload/reload
  workflow exposed to developers today.
- **Unsigned modules are rejected.** There is no SDK test-signing bypass;
  signed development builds use the owner's Creator key outside the repo.

## Build

```sh
bash build.sh
```

Stage 1 compiles `src/lib.rs` for `x86_64-unknown-none` (rlib).
Stage 2 (needs `PURPLE_OS_ROOT`) runs the kernel builder to emit its
fixed fixture module set into `out/` for inspection with
`aegis inspect out/<module>.apdrv`.

## Known limitations (read before relying on this)

- **No Rust-object → APDRV pipeline exists upstream.** The kernel builder
  assembles hand-written fixture entrypoints; it does not consume the
  Rust rlib from stage 1. The fixture `.apdrv` is therefore a structural
  demo of the format/ABI, **not** a compiled build of `src/lib.rs` and
  not a hardware driver. Building that pipeline is documented blocker work (capability matrix), not something this template fakes.
- Fixture entrypoints perform no hardware access. Real device drivers
  additionally need kernel symbols (imports), DMA/MMIO handling, and
  concurrency/interrupt contracts that only exist in-kernel today.
- Interrupt/DMA/memory-ownership contracts are **not** documented here
  beyond the verified header/loader behaviour, because upstream does not
  yet expose them as a stable driver ABI surface.

## Validation

```sh
aegis inspect out/cpu.apdrv        # structural check mirrors the loader
aegis inspect out/gpu.apdrv        # GPU bundle form is also recognized
```

Structural validity ≠ loadable: kernel AegisDetect signature verification
decides on-target (see `SDK/docs/SECURITY_AND_TRUST.md`).
