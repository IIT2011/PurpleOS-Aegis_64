# Driver development — `.apdrv`

Canonical spec: `docs/APDRV_FORMAT_SPECIFICATION.md` +
`src/kernel/apdrv.rs` in PurpleOS-Aegis_64. This page states only what
was verified in the loader/builder; kernel-internal contracts that are
not a stable ABI are called out as such.

## Format (APDRV100 v3)

240-byte header (magic, version 3, `AEGISMOD` type, name/description/
author, module version, section offsets/sizes, import/export/reloc
table locations, entry offsets relative to `.text`, PCI target
vendor/device, flags, CRC-32 with its own field zeroed, `reserved`),
then import table (40-byte entries: name + resolved address),
relocation table (20-byte entries), `.text`/`.rodata`/`.data`
sections, and a 512-byte ASCII-hex RSA-2048 signature trailer over the
whole payload. GPU bundles prepend an `APDRVGPU` header (two member
lengths, ≤256 KiB total); each member is signed/validated separately.

## Loader contract (verified behavior)

Order of checks in `load_binary`: header shape → ABI major
(`reserved` low 16: 0 legacy fixture or 2 current; anything else
rejected) and capability mask (subset of DMA-coherent/PCI/MMIO/net
exports) → AegisDetect signature verification → CRC-32 → section/table
bounds inside the signed payload → pairwise overlap rejection →
entrypoints within `.text` (`0xFFFFFFFF` = absent) → `ENFORCE_WX` flag
required → W^X page-aligned mapping per section (text RX, rodata R,
data/bss RW; never W+X in one page).

Imports resolve against the kernel symbol table (`ksym`); an
unresolved import fails the load closed. Relocation types: NONE,
64-bit absolute, PC32, PLT32, 32-bit absolute; `sym_index ≥ 0xFFF0`
denotes section bases (text/rodata/data/bss/module).

## Lifecycle

- `entry_init` runs at load; `entry_probe(vendor, device)` runs for
  auto-probe modules on each matching PCI discovery — return 0 to bind.
  `0xFFFF` header IDs are wildcards: wildcard modules must self-check
  device generation before touching hardware.
- `entry_ioctl(cmd, arg)` dispatches control commands (fixture
  convention: `0x1001` get-status, `0x1002` reset — define your own in
  `driver.toml` and document them; there is no global ioctl registry).
- `entry_fini` exists for cleanup. Reloading an already-loaded module
  name is idempotent (existing slot returned); **there is no general
  unload/reload workflow for developers today** — updates mean a new
  signed image/reboot or the kernel's own insmod path. Do not design
  around hot-unload.

## What the SDK provides today

- `aegis inspect <module.apdrv>` — full structural mirror of the loader
  checks (header, ABI, CRC, bounds, overlap, entries, W^X, imports,
  relocs, unsigned-fixture detection), GPU bundles included.
  Signature *authenticity* is not decidable host-side (Creator key) and
  is reported as such.
- `aegis new driver <name>` — entrypoint source (exact ABI surface),
  `driver.toml` declaration, two-stage `build.sh`:
  1. compile the Rust source for `x86_64-unknown-none` (proves it builds);
  2. optionally run the kernel builder (`$PURPLE_OS_ROOT`) to emit its
     fixture modules for inspection.

## Honest limitations (blockers, not fine print)

- **No Rust-object → APDRV pipeline.** The kernel builder hand-assembles
  fixture entrypoints for a fixed module set and states they are not
  production hardware drivers. Stage-2 output is therefore a structural
  demo and is *not* a compiled build of your Rust source. A relocatable
  Rust→APDRV builder (object extraction + reloc/import generation)
  does not exist upstream yet.
- **Unsigned fixtures never load.** Signing requires the owner's
  Creator RSA key (outside the repo). The SDK offers no test-signing
  bypass and never will weaken this.
- **Interrupt, DMA, MMIO, and concurrency contracts are kernel-internal
  today.** Header capability bits exist (DMA-coherent/PCI/MMIO/net
  exports) and `ksym` exports helpers (e.g. bus mastering, coherent
  allocation), but there is no stable documented driver ABI for IRQ
  registration or DMA ownership for third parties. Real hardware
  drivers are currently developed in-kernel; treat external APDRV
  development as fixture-stage until that ABI is published.
- Distinguish: *fixture modules* (builder demos) ≠ *dynamically loaded
  but kernel-reliant modules* ≠ *real hardware drivers* (compiled-in
  kernel functionality). The SDK template produces the first kind for
  inspection and the source shape for the third.

## Naming / placement conventions (upstream)

Family packages (`storage.apdrv`, `network.apdrv`, …) and
chipset-specific packages on the image live under `/System/Drivers/`;
lookup is case-insensitive with specific-before-generic matching.
These are image-layout conventions owned by the kernel builder —
third-party modules do not get installed by the SDK today.
