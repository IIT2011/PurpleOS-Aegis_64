# PC Speaker driver as an APDRV ABI v3 module

Ported from the kernel-resident backend `src/drivers/audio_pcspk.rs`
(8254 channel 2 + ISA speaker gate at port `0x61`) into
`drivers-modules/pcspk/`, an APDRV ABI v3 module using the `CAP_AUDIO`
surface from `drivers-modules/sdk`.

## Deliverables

| File | Purpose |
|---|---|
| `Cargo.toml` | `aegis64-driver-pcspk` no_std rlib depending on `aegis-driver-sdk` (path `../sdk`) |
| `src/lib.rs` | Driver implementation + `AudioOpsV1` static + `apdrv_module!` metadata |
| `REPORT.md` | This report |

Nothing outside `drivers-modules/pcspk/` was modified.

## Design

The module is not a PCI device (the PC speaker is an ISA-class one-bit
output), so its match table is empty and it registers itself from the
module init path:

```
driver_init()  -> audio_pcm_register(&PCSPK_OPS) -> kernel audio_register
driver_fini()  -> audio_pcm_unregister(slot)
```

Port I/O goes through the ABI v3 `port_read_u8` / `port_write_u8` kernel
imports (`CAP_PCI`), so no inline asm or kernel symbols are needed.
`CAP_AUDIO` covers `audio_register` / `audio_unregister`, and `log_str`
is unconditionally available.

### `AudioOpsV1` mapping

The kernel PC speaker backend has no PCM queue; the ABI callbacks map
onto the same tone/gate model:

| Callback | Behaviour |
|---|---|
| `probe` | Silence the gate, program a 1 kHz default tone, mark ready. Returns 0. |
| `start` | Re-program 8254 channel 2 for the stored tone and open the gate (bits 0-1 of port 0x61). |
| `stop` | Close the gate, clear sounding/volume. |
| `set_volume` | 0 mutes; any non-zero value is full on (reported back as 255). The speaker has no amplitude control. |
| `get_volume` | `0` or `255`. |
| `is_streaming` | 1 while the gate is open. |
| `position` | Always 0 (no DMA or sample ring). |
| `submit_pcm` | **Honestly rejected** with `-EOPNOTSUPP` (-95) for non-empty buffers; logs once. |
| `quiesce` / `release` | Silence the gate; `release` also clears the ready flag. |

Tone range is clamped to what the 16-bit 8254 divisor can represent
(~18 Hz .. 20 kHz at the 1.193182 MHz PIT input clock), identical to the
kernel backend.

### Why `submit_pcm` rejects instead of approximating

`AudioOpsV1::submit_pcm` receives raw interleaved 16-bit stereo bytes
with no sample rate, and the ABI exposes no clock import for a timed
square-wave playback loop. The 1-bit speaker also cannot reproduce
amplitude. A "square-wave approximation" would therefore be a guess at
both pitch and duration; the driver returns a negative error so the
facade can fall back to a real PCM backend, and logs the limitation
once. Callers that want a tone use `start`/`stop`/`set_volume`.

The kernel backend's `beep(freq, ms)` busy-wait has no ABI equivalent
(every callback must not sleep); a caller can emulate it with
`start`, a sleep, `stop`.

## Packaging

Built with the isolated target dir `/tmp/opencode/target-pcspk`:

```
python3 scripts/build_driver_apdrv.py --crate-dir drivers-modules/pcspk \
  --name pcspk --vendor 0x0000 --device 0x0000 --abi-major 3 --caps 0x402 \
  --exports "" --out /tmp/opencode/pcspk.apdrv \
  --target-dir /tmp/opencode/target-pcspk
```

Result:

```
[build] merging 1 object file(s) from libaegis64_driver_pcspk.rlib
[OK] /tmp/opencode/pcspk.apdrv (3990 bytes) text=1230 rodata=396 data=4 bss=12
imports=['port_read_u8', 'port_write_u8', 'log_str', 'audio_unregister', 'audio_register']
relocs=96 exports=[]
```

Container checks (parsed back from the output):

- Magic `APDRV100`, version 3, type `AEGISMOD`, ABI major 3.
- Header capability mask `0x402` = `CAP_AUDIO` (0x400) | `CAP_PCI` (0x2).
- Metadata descriptor `APM3` v3, 64 bytes at rodata offset 0, caps `0x402`,
  match count 0, all five lifecycle offsets absent (`0xFFFFFFFF`).
- Entry points: `driver_init`, `driver_fini`, `driver_probe` present in text.
- CRC-32 recomputed and matches the stored checksum.
- Every import is in the packager/kernel allowlist.

The image is **unsigned** (no `--signing-key` was passed); no keys were
touched.

## Verification status

- Compile: **passes** (`cargo build --release`, `x86_64-unknown-none`,
  via the APDRV packager).
- Package: **passes** (APDRV v3 container as described above).
- Runtime/hardware: **not verified**. No signed image can be booted in
  this environment and the PC speaker was not exercised; do not claim
  module-provided audio until a Creator-signed QEMU/real-hardware run
  proves registration and a gated tone.
