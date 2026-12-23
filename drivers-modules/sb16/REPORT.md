# Sound Blaster 16 APDRV module (ABI v3)

Status: **built and packaged (unsigned), compile-verified**. No hardware or
emulator verification was possible in this environment; runtime behaviour is
unproven.

## Deliverables

| File | Purpose |
|---|---|
| `Cargo.toml` | Isolated `no_std` driver crate (`aegis64-driver-sb16`) depending on `../sdk` |
| `src/lib.rs` | SB16 DSP + 8237 DMA port, `AudioOpsV1` sink, APDRV v3 metadata and entries |
| `REPORT.md` | This report |

## Source

Ported from the kernel-resident driver `src/drivers/audio_sb16.rs` (the
`AudioBackend` contract in `src/drivers/audio_backend.rs`). The DSP/8237
register programming, ring accounting, polling/refill logic, volume mapping
and bounded hardware waits are preserved; the module wrapper is modelled on
`drivers-modules/virtio-blk` and the SDK's `AudioOpsV1` surface.

## APDRV ABI contract

- **ABI major:** 3 (`ApdrvMetaV3` descriptor via `apdrv_module!`).
- **Capabilities:** `CAP_AUDIO | CAP_PCI | CAP_DMA_COHERENT` = `0x403`.
  - `CAP_AUDIO` for `audio_register` / `audio_unregister`.
  - `CAP_PCI` for the `port_read_u8` / `port_write_u8` imports (the kernel
    gates all `port_*` imports on the PCI capability bit, as for RTL8139).
  - `CAP_DMA_COHERENT` for `dma_alloc_coherent` / `dma_free_coherent`.
  - No `CAP_MMIO` / `CAP_IRQ`: the SB16 is PIO-polled and no interrupt is
    registered.
- **Imports used:** `audio_register`, `audio_unregister`,
  `dma_alloc_coherent`, `dma_free_coherent`, `log_str`, `port_read_u8`,
  `port_write_u8`.
- **Exports:** none (`--exports ""`).
- **Header entries:** `driver_init`, `driver_fini`, `driver_probe`.
  Lifecycle ops `apdrv_remove`, `apdrv_suspend`, `apdrv_resume`,
  `apdrv_shutdown` are present (`apdrv_handoff` is absent).
- **Match table:** empty. ABI v3 match entries are PCI-only (`bus` must be
  `BUS_PCI`; the loader rejects anything else), and an ISA card has no PCI
  ID. The header target is vendor/device `0x0000/0x0000`, so
  `driver_probe(handle)` is never invoked; it returns `PROBE_NOMATCH`
  defensively. Discovery happens in `driver_init` by probing the DSP
  signature at I/O `0x220`.

## Design

`driver_init` runs at module load:

1. DSP reset at `0x220` and wait for the `0xAA` signature.
2. `0xE1` version command; the sink is only offered when the major version
   is >= 4 (a real SB16).
3. Coherent DMA allocation of `32 KiB + 64 KiB`; the ring is aligned to a
   single 64 KiB ISA DMA page and rejected if it lies above the 16 MiB ISA
   address limit.
4. Mixer setup (IRQ 5, DMA 1/5, stereo), 44.1 kHz rate, speaker on, volume.
5. `audio_pcm_register(&OPS)`; the returned slot is kept for `driver_fini`.

If no card answers, init logs and returns 0, so the module loads but no sink
is registered. `driver_fini` unregisters the sink (which runs the table's
`quiesce` + `release`) or releases hardware directly if none was registered.

### AudioOpsV1 mapping

| SDK field | SB16 implementation |
|---|---|
| `probe` | Returns 0 when the card is initialised |
| `submit_pcm` | Copies whole 4-byte stereo frames into the ring, polls/refills, returns bytes accepted |
| `start` | Speaker on, re-program rate, refill |
| `stop` | Halt 16-bit DMA, mask channel 5, ack, clear ring |
| `set_volume` / `get_volume` | Mixer master/voice attenuation (0-255 scale) |
| `is_streaming` | Armed block in flight |
| `position` | Cumulative bytes played, after a poll/refill |
| `quiesce` | Halt + mask + ack without touching the buffer |
| `release` | `quiesce` plus freeing the DMA ring |

### Differences from the kernel-resident driver

- `AudioBackend` is replaced by the SDK `AudioOpsV1` table; `is_available`
  is subsumed by `probe` and the registration gate.
- PurpleDetect registration is not available to APDRV modules, so the
  device is not announced there.
- The kernel driver calls `pic::set_mask(5)`. The module ABI does not export
  the PIC helper, so the same 8259 mask bit is set with direct port I/O
  (`0x21`), using the already-required `CAP_PCI` port access. This has the
  same global side effect as the compiled-in driver and is not coordinated
  with the kernel's `PIC_LOCK`; the mask is never cleared again.
- No IRQ is allocated or registered (identical polling model to the kernel
  driver); the DSP interrupt latches are acknowledged while polling.
- The kernel `Spinlock` is replaced by a local `AtomicBool` spinlock; all
  state and hardware access is serialised by it.

## Build verification

Command (from the repository root, isolated target dir):

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/sb16 --name sb16 \
  --desc "Sound Blaster 16 ISA PCM (module)" \
  --vendor 0x0000 --device 0x0000 \
  --abi-major 3 --caps 0x403 --exports "" \
  --out /tmp/opencode/sb16.apdrv \
  --target-dir /tmp/opencode/target-sb16
```

Result:

```text
[OK] /tmp/opencode/sb16.apdrv (10349 bytes) text=3918 rodata=467 data=104 bss=1
imports=['port_read_u8', 'port_write_u8', 'dma_free_coherent', 'audio_unregister',
         'dma_alloc_coherent', 'log_str', 'audio_register'] relocs=267 exports=[]
```

Additional checks on the packaged image:

- Header: `APDRV100` v3, type `AEGISMOD`, `reserved = 0x04030003`
  (ABI major 3, caps `0x403`), CRC-32 matches.
- Metadata at `.rodata` offset 0: magic `APM3`, version 3, size 64,
  `caps_hi = 0`, `match_count = 0`, lifecycle offsets within text.
- `cargo build` for `x86_64-unknown-none` completes without warnings.

## Limitations / not verified

- **No hardware or QEMU run:** compile and packaging only. Playback,
  polling/refill accounting and volume have not been exercised.
- The image is **unsigned** (no signing key was used).
- The ISA DMA ring must be allocated below 16 MiB. The generic coherent
  allocator makes no such guarantee, so on a machine with memory above
  that limit the driver declines to register and logs it (same behaviour
  as the kernel driver).
- The card's IRQ line is masked directly rather than through the kernel PIC
  API (see above).
- Runtime unload remains unsafe per `docs/DRIVER_ABI.md`; boot-time loading
  is the supported lifecycle.
