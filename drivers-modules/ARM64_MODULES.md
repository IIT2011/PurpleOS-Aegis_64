# ARM64 APDRV modules

Status of the APDRV driver modules in this directory on AArch64
(`aarch64-aegis64`), next to the existing x86_64
(`x86_64-unknown-none`) output. Build/package evidence only - no
hardware or emulator run was performed (see [Gaps](#gaps)).

## The `--target` option

`scripts/build_driver_apdrv.py` accepts:

```
--target x86_64-unknown-none   # default, existing behaviour
--target aarch64-aegis64       # alias for aarch64-aegis64.json at the repo root
```

Any Rust target triple or `*.json` target-spec path is accepted;
`x86_64-aegis64` works as an alias for `x86_64-aegis64.json` too.
All the existing flags (`--crate-dir`, `--name`, `--vendor`, `--device`,
`--abi-major`, `--caps`, `--exports`, `--entry-*`, `--out`,
`--target-dir`, `--signing-key`, ...) are unchanged.

For a JSON target the script hands the spec to **rustc** directly:
`RUST_TARGET_PATH` is pointed at the spec's directory and cargo is invoked
with `--target <spec-stem>`; no `-Zjson-target-spec` is used. Because a
custom target has no precompiled `core` in the sysroot, the build uses
`-Z build-std=core,compiler_builtins` from the installed `rust-src`
(with `RUSTC_BOOTSTRAP=1` and `-Zunstable-options` on the stable
toolchain). Use an isolated `--target-dir` per module/target to avoid
lock contention, e.g. `/tmp/opencode/target-<name>-arm`.

Example (the shape used for every row below):

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/sata --name sata \
  --desc "AHCI/SATA host controller (module)" \
  --vendor 0x0000 --device 0x0000 \
  --abi-major 3 --caps 0x87 --exports "" \
  --target aarch64-aegis64 \
  --out /tmp/opencode/apdrv-work/sata-aarch64.apdrv \
  --target-dir /tmp/opencode/target-sata-arm
```

All packages below were built **unsigned** (no `--signing-key`; no key was
read, used or touched).

## Per-module results

Flags follow each module's `REPORT.md` (`--caps`, `--exports`,
`--entry-probe`, vendor/device); `--abi-major 3` everywhere.

| Module | x86_64 | aarch64 | Package size (x86_64 / aarch64) |
|---|---|---|---|
| sata | OK | OK | 18,885 / 17,238 B |
| nvme | OK | OK | 12,830 / 16,056 B |
| ide | OK | OK | 38,381 / 33,560 B |
| scsi | OK | OK | 24,929 / 24,260 B |
| usb | OK | OK | 67,444 / 59,824 B |
| sd | OK | OK | 14,238 / 10,190 B |
| hda | OK | OK | 11,220 / 6,621 B |
| ac97 | OK | OK | 11,261 / 7,817 B |
| es1370 | OK | OK | 10,824 / 6,117 B |
| sb16 | OK | OK | 10,357 / 5,535 B |
| cs4231a | OK | OK | 12,803 / 8,153 B |
| gus | OK | OK | 17,255 / 9,285 B |
| adlib | OK | OK | 10,320 / 5,764 B |
| pcspk | OK | OK | 3,998 / 2,632 B |
| usb-audio | OK | OK | 19,302 / 12,304 B |
| virtio-snd | OK | OK | 25,762 / 18,002 B |

"OK" means the crate compiled for the target and the APDRV v3 container was
packaged and passed an independent structural check: header magic/version,
CRC32, contiguous section layout, import allowlist, relocation type/symbol
indexes/offsets inside mapped sections, ABI v3 metadata descriptor
(magic/version/size, match-table bounds, lifecycle entry offsets) and - for
AArch64 - that every `B`/`BL` in `.text` branches inside `.text`.

Module-specific flags used:

| Module | caps | exports | other |
|---|---|---|---|
| sata | 0x87 | - | |
| nvme | 0x87 | - | |
| ide | 0x82 | `atapi_eject,atapi_load_tray` | |
| scsi | 0x87 | - | vendor 0x1AF4 device 0x1048 |
| usb | 0x87 | - | |
| sd | 0x86 | - | |
| hda | 0x407 | - | vendor 0x8086 device 0x2668 |
| ac97 | 0x403 | - | |
| es1370 | 0x403 | - | vendor 0x1274 device 0x5000 |
| sb16 | 0x403 | - | |
| cs4231a | 0x403 | - | |
| gus | 0x403 | - | |
| adlib | 0x402 | 10 `adlib_*` names | `--entry-probe ""` |
| pcspk | 0x402 | - | |
| usb-audio | 0x401 | - | |
| virtio-snd | 0x407 | - | vendor 0x1AF4 device 0x1059 |

## Source changes for AArch64

None were needed. The modules already gate the architecture-specific
pieces:

- `virtio-snd/src/lib.rs` uses `core::arch::x86_64::_rdtsc` on x86_64 and
  `CNTVCT_EL0` on aarch64.
- `usb/src/lib.rs` provides a local `memcmp` on non-x86_64 targets (the
  AArch64 code generator emits calls to it).
- The x86 port-I/O helpers used by the ISA/PCI drivers (`port_read_*`,
  `port_write_*`) are APDRV imports, and the import surface is the same on
  both architectures; the SDK declarations compile unchanged for AArch64.

The x86_64 packaging path, flags and output were left untouched: `sata`
was verified byte-identical before and after the `--target` work
(18,885 B). A few x86_64 sizes differ by 8-16 bytes from the historical
numbers recorded in the modules' `REPORT.md`; that is toolchain/tree
drift on the unchanged x86_64 path, not a regression from this work.

## Gaps

- **No runtime verification.** Nothing here was booted on ARM64 hardware
  or an emulator; the modules were compiled, packaged and structurally
  checked only. Interrupt, DMA and MMIO behaviour on AArch64 is untested.
- **No AArch64 APDRV load test.** The QEMU test scripts in `scripts/` are
  x86_64; there is no aarch64 equivalent that loads these images through
  the kernel loader.
- **Port-I/O backend is x86-only in the kernel.** `src/kernel/ksym.rs`
  implements the `port_read_*`/`port_write_*` imports with
  `arch::x86_64::io` instructions; there is no AArch64 port-I/O
  implementation, so the legacy ISA modules (sb16, gus, adlib, pcspk,
  cs4231a, hda, ac97, es1370, ide) package but have no meaningful AArch64
  port access path yet. This is kernel-side (`src/`), outside this
  module work.
- **Strict alignment.** The aarch64 target spec enables `+strict-align`;
  drivers that peek at packed DMA/MMIO structures must stay alignment-safe
  on hardware.
- **Relocation coverage.** The packager resolves the AArch64 relocation
  types rustc currently emits (ABS64/32, PREL32, ADR/ADRP, ADD/LDST
  lo12, MOVW, B/BL, ADR_GOT_PAGE/LD64_GOT_LO12_NC). A future compiler that
  emits another type would be rejected loudly at package time.
- **Unsigned images only.** These are build products under
  `/tmp/opencode/apdrv-work/`; nothing was signed or staged into
  `build/`.
