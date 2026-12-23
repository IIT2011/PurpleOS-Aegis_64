# Adlib / OPL2 APDRV module report

Port of the kernel-resident Adlib/YM3812 backend
(`src/drivers/audio_adlib.rs`) to an APDRV ABI v3 driver module.

## Deliverables

- `Cargo.toml` — standalone no_std crate `aegis64-driver-adlib`
  (rlib, depends on `../sdk`).
- `src/lib.rs` — the OPL2 driver: register timing, patch bank, F-number
  math, nine-channel state, and the exported FM control surface.
- This report.

## Registration decision: not an `AudioOpsV1` PCM sink

**The module does not call `audio_pcm_register`, and does not import any
`audio_*` symbol.**

The OPL2 is an FM synthesizer: it generates nine two-operator voices
internally and has no sample FIFO, PCM DAC, or any other path that accepts
a PCM byte stream. The only output is the analog FM signal.

The APDRV audio table is a PCM-sink contract:

- `AudioOpsV1::submit_pcm` is mandatory. The kernel's
  `driver_audio_register` (`src/drivers/audio.rs`) rejects any table whose
  `submit_pcm` is `None` (`AUDIO_ERR_BOUNDS`), so there is no way to
  register an FM-only control surface through it.
- A registered module sink takes priority over every compiled-in backend:
  `set_volume`, `get_volume`, `is_available`, `is_streaming`,
  `start_stream`, `stop_stream`, `submit_pcm` and `get_stream_position` all
  consult `MODULE_AUDIO` before HDA or the native backends.

Filling in `submit_pcm` with the original backend's no-op (log once,
accept 0 bytes) would satisfy the type checker but not the contract: the
module would shadow real PCM hardware (HDA/AC'97/SB16/...) on machines
that have both, and every PCM stream would be silently discarded. That is
worse than not registering, so the module stays out of the PCM registry.

There is no PCM-capable path to expose either: the OPL2 is write-only
(registers cannot be read back, and no digitized audio is produced). The
PCM-capable members of the Adlib/Sound Blaster family are the SB DSP
paths already covered by `audio_sb16.rs`; they are a different device and
driver.

Instead the module exports the FM control surface by name from the APDRV
export table, so a future FM-aware kernel facade (or a later ABI addition)
can resolve and drive it. The current kernel only resolves `net_*`,
`blk_*`-style registration and the `apdrv_*` lifecycle names from the
export table, so these exports are not consumed today; that is the
documented follow-up work.

## Exported FM surface

All exports are `extern "C"`, `#[no_mangle]`, and live in the text
section of the export table.

| Export | Signature | Semantics |
|---|---|---|
| `adlib_probe` | `fn() -> i32` | Presence test + chip init. Idempotent. 0 = ready, `-19` (`-ENODEV`) = no OPL2. |
| `adlib_is_ready` | `fn() -> i32` | 1 when initialized. |
| `adlib_note_on` | `fn(channel: u8, note: u8, velocity: u8) -> i32` | MIDI note on channel 0..=8; velocity 0 = note off. 0 = ok, `-22` (`-EINVAL`) bad channel, `-19` not ready. |
| `adlib_note_off` | `fn(channel: u8) -> i32` | Release the note (envelope release rate takes over). |
| `adlib_program` | `fn(channel: u8, patch: u8) -> i32` | Select one of the built-in voices. |
| `adlib_set_master_volume` | `fn(volume: u8) -> i32` | 0..=255; applied as carrier attenuation (OPL2 has no global volume register). |
| `adlib_get_master_volume` | `fn() -> u32` | Current volume 0..=255. |
| `adlib_is_streaming` | `fn() -> i32` | 1 while any channel is keyed on. |
| `adlib_stop_all` | `fn() -> i32` | Key off every channel. |
| `adlib_patch_count` | `fn() -> u32` | Number of built-in voices (8). |

The register-level code is preserved from the kernel driver: status
handshake with bounded waits, 6/36 status reads after index/data writes,
the timer-based presence test, the quick-and-dirty register reset, the
operator-offset layout (carrier = modulator + 3), the Q16 F-number math,
and the KSL/TL level scaling for master volume and velocity.

## Loader entries, match table and capabilities

- `driver_init()` probes the fixed ISA window (0x388/0x389) and logs the
  result. It returns 0 even when no chip answers, so the module stays
  loaded and its exports report `-ENODEV`; there is no device handle to
  fail a probe on.
- `driver_fini()` keys off all channels and marks the synthesizer
  unavailable.
- **No match table entries.** The Adlib card is an ISA device at fixed
  I/O ports; there is no PCI vendor/device ID to match, so `entry_probe`
  is absent (`u32::MAX`) and the match count is 0. Hardware bring-up
  happens in `driver_init`.
- No `apdrv_*` lifecycle ops are exported: the module never binds a
  device handle, so remove/suspend/resume/shutdown have nothing to act on.

Capabilities: **`0x402` = `CAP_PCI` (0x2) | `CAP_AUDIO` (0x400)**.

- `CAP_PCI` is required because the APDRV import gate classifies
  `port_*` PIO imports under the PCI capability bit (see
  `docs/DRIVER_ABI.md` and `src/kernel/apdrv.rs`), even though the card is
  ISA.
- `CAP_AUDIO` declares the driver class. It is not used to gate any
  import here because no `audio_*` symbol is imported.

Imports used: `port_read_u8`, `port_write_u8`, `log_str` (all allowlisted).
No DMA, MMIO, IRQ, firmware or PCI config imports.

## Build and package result

Built with the isolated target directory (no signing):

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/adlib --name adlib \
  --desc "Adlib/YM3812 OPL2 FM synthesizer (APDRV v3)" \
  --vendor 0x0000 --device 0x0000 \
  --abi-major 3 --caps 0x402 \
  --exports "adlib_probe,adlib_is_ready,adlib_note_on,adlib_note_off,adlib_program,adlib_set_master_volume,adlib_get_master_volume,adlib_is_streaming,adlib_stop_all,adlib_patch_count" \
  --entry-probe "" \
  --out /tmp/opencode/adlib.apdrv \
  --target-dir /tmp/opencode/target-adlib
```

Result: `[OK] /tmp/opencode/adlib.apdrv (10304 bytes) text=4384
rodata=304 data=56 bss=1 imports=['port_read_u8', 'port_write_u8',
'log_str'] relocs=240 exports=[10 adlib_* names]`.

Header sanity check of the packaged image: `APDRV100` v3 `AEGISMOD`,
ABI major 3, caps `0x402`, metadata `APM3` v3 64 bytes at rodata offset 0
with `caps_hi = 0`, match count 0, lifecycle ops absent,
`entry_init`/`entry_fini` present, `entry_probe`/`entry_ioctl` absent.

`cargo build` of the crate produces no warnings.

## Verification status and limitations

- Compile/package verified only. No hardware verification was possible
  in this environment (no OPL2 hardware, and the image is unsigned; a
  production kernel would reject it at AegisDetect).
- The chip is assumed to live at the fixed Adlib window 0x388/0x389. The
  compiled-in `audio_adlib` backend probes the same port, so on a system
  where that backend is also active both drivers touch the same write-only
  chip with no shared ownership state. The module does not register with
  the audio facade, so the facade's backend remains the authoritative
  owner; coordinating FM ownership is future work.
- The exports are not consumed by the current kernel: the export table
  resolver only knows `net_*` and the `apdrv_*` lifecycle names. Wiring an
  FM-aware facade would require a kernel-side consumer (out of scope for
  this module, which may only touch `drivers-modules/adlib/`).
