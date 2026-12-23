# Crystal CS4231A audio driver module — port report

Crate: `drivers-modules/cs4231a/` (`aegis64-driver-cs4231a`)
Target: `x86_64-unknown-none`, APDRV ABI v3, unsigned build (no signing key used)
Status of verification: **compile/package only** (no QEMU, no hardware).

## 1. Summary

This module ports the kernel-resident Crystal CS4231A (Windows Sound System)
ISA audio backend into an independently loadable APDRV v3 driver:

- `src/drivers/audio_cs4231a.rs` → `drivers-modules/cs4231a/src/lib.rs`
- `AudioBackend` → `AudioOpsV1` registered through `audio_pcm_register`
  (`audio_register` import), unregistered through `audio_pcm_unregister`
  (`audio_unregister`)
- `crate::arch::x86_64::io::{inb,outb,io_wait}` → APDRV
  `port_read_u8` / `port_write_u8` imports
- `crate::drivers::dma::{alloc_coherent,free_coherent}` →
  `dma_alloc_coherent` / `dma_free_coherent` imports
- `crate::sync::Spinlock` → a module-local `AtomicBool` spin guard

The codec is a fixed-configuration ISA part: four I/O ports at `0x534`
(index/data/status/PIO), 8237 8-bit DMA channel 3 and IRQ 9. Playback is
16-bit signed stereo at 44.1 kHz in mode 2, staged in a coherent 32 KiB ring
and drained in 4 KiB blocks by the 8237.

## 2. Ported functions

| Kernel item | Module item | Notes |
|---|---|---|
| `CS_BASE/CS_IRQ/CS_DMA`, port and indirect-register constants | same constants | unchanged |
| `delay_us`, `wait_init`, `codec_write`, `codec_read`, `codec_write_mce`, `mce_up`, `mce_down` | same | port I/O through `port_*` imports; every wait bounded |
| `volume_value`, `apply_volume` | same | 6-bit attenuation + mute bit |
| `format_rate_bits` | same | uses `get_unchecked` under the loop guard to avoid a bounds-check panic path |
| `calibrate`, `configure_codec` | same | auto-calibration timeout only logs and continues |
| `dma_mask`, `dma_remaining`, `dma_program`, `ack_irq` | same | 8237 channel 3 |
| `arm_block`, `poll_and_refill` | same | ring wrap via a mask instead of `%` (see §6) |
| `cs4231a_probe` | `probe_codec` + registration in `driver_init` | see §3 |
| `cs4231a_submit_pcm/start/stop/set_volume/get_volume/streaming/position` | `cs_submit_pcm/cs_start/cs_stop/cs_set_volume/cs_get_volume/cs_is_streaming/cs_position` | exported as `AudioOpsV1` callbacks |
| `AudioBackend` static `BACKEND` | `AudioOpsV1` static `AUDIO_OPS` | `version = 1`, `size = AUDIO_OPS_SIZE`, name `cs4231a` |
| kernel `purple_detect::register` | not ported | replaced by `log_str` diagnostics |
| kernel `pic::set_mask(CS_IRQ)` | not ported | a module has no PIC access; see §5 |
| kernel `Spinlock<Cs4231State>` | `AtomicBool` guard + `static mut` state | single-instance driver |

## 3. Binding model

The CS4231A is an **ISA** device. It has no PCI identity, and the ABI v3
match table is only evaluated for `BUS_PCI` records
(`v3_match_score` returns `None` for other buses). There is therefore no
match entry that could ever bind this driver:

- `apdrv_module!` is invoked with `matches: []` (metadata `match_count = 0`).
- The APDRV header is built with `--vendor 0x0000 --device 0x0000`; ABI v3
  matching does not use those header fields.
- `driver_probe(handle)` exists only because the packager's default
  entry-probe name is `driver_probe`; it always returns `PROBE_NOMATCH` and
  is never called.

Hardware detection and registration happen in `driver_init` instead:

1. Probe the fixed WSS window at `0x534` (INIT bit, ID nibble `0xA`, mode 2,
   chip version `0xA0`).
2. Acknowledge stale codec IRQs, auto-calibrate, program 16-bit stereo
   44.1 kHz, pin control and volume.
3. Allocate `DMA_BYTES + 64 KiB` coherent memory, reject anything that is not
   fully below the 16 MiB ISA limit, align the 32 KiB ring inside one 64 KiB
   DMA page.
4. Publish the ring in the driver state and call `audio_pcm_register`.

If no codec answers, init logs and returns 0 (module loads but registers
nothing). If the codec is present but the DMA ring cannot be allocated inside
the ISA window, init logs and returns 0 as well; a failed `audio_register`
returns -5. The DMA page must be reachable by the 8237 (24-bit address).

## 4. Kernel services needed

Declared capabilities: `CAP_AUDIO | CAP_DMA_COHERENT | CAP_PCI` (header caps
`0x403`, metadata caps word `0x403`). `CAP_PCI` is required because the
kernel gates `port_*` imports on it ("PIO rides the PCI bit"); it is not a
claim that the card is PCI.

| Import | Capability | Use |
|---|---|---|
| `port_read_u8`, `port_write_u8` | `PCI` | codec ports `0x534..0x536`, 8237 registers, `0x80` delay cycles |
| `dma_alloc_coherent`, `dma_free_coherent` | `DMA_COHERENT` | 32 KiB playback ring + alignment slack |
| `audio_register`, `audio_unregister` | `AUDIO` | register/remove the `AudioOpsV1` PCM sink |
| `log_str` | — | diagnostics |
| `memcpy`, `memset` | — | compiler-rt surface (`copy_nonoverlapping`, `write_bytes`) |

No IRQ, MMIO, firmware or DMA-map imports are used. The driver polls the
8237 remaining count, exactly like the kernel original.

## 5. What must remain in the kernel / handoff needs

1. **Boot ordering and double ownership.** `drivers::audio::init()` runs
   before `apdrv::init()`. The compiled-in CS4231A backend probes first on
   the same hardware, configures the same codec, programs the same 8237
   channel 3 and masks IRQ 9. When the module then loads it re-probes and
   re-programs the device without quiescing the compiled-in backend. The
   module PCM sink is preferred by the facade (`with_module`), so playback
   routes through the module, but the compiled-in backend still holds its
   state. Audio has no takeover/handoff path yet (`driver_model` marks no
   boot core for ISA audio); a real deployment must remove the compiled-in
   backend or implement handoff.
2. **No PIC access from a module.** The kernel driver masks IRQ 9 because it
   never services the codec interrupt. The module does not touch the 8259
   (it would mutate global interrupt state). It also never sets the codec's
   interrupt-enable bits and acknowledges the IRQ status on every completed
   block, but if the PIC line is unmasked by other software a completion IRQ
   can still be delivered. IRQ allocation imports are MSI/MSI-X and need a
   PCI device handle, so they do not apply to ISA IRQ 9.
3. **No ISA device model.** APDRV devices are PCI/ACPI records; the module is
   loaded by file presence and probes fixed ports itself. There is no handle,
   no resource negotiation and no hotplug/unplug signal for the card.
4. **16 MiB DMA window.** `dma_alloc_coherent` draws from the general frame
   allocator. Early boot allocations are usually low, but nothing guarantees
   it; when the buffer lands above 16 MiB the module declines to register
   rather than handing the 8237 an unreachable address.
5. **Shared DMA channel.** Channel 3 of the first 8237 is also used by the
   compiled-in Gravis Ultrasound backend. Only one backend probes per boot in
   the facade, but a module running alongside a compiled-in backend would
   fight over the channel. Handoff is the missing piece, as with the codec.
6. **Runtime unload is not safe** per the driver ABI. `driver_fini`
   unregisters the PCM sink (the facade calls `quiesce` then `release`), but
   callers that already copied the ops table are not quiesced by the kernel.
7. **Core-library restrictions.** Modules cannot import non-inlined `core`
   symbols, so the port avoids slice indexing, `copy_from_slice` and a
   remainder by a runtime divisor; it logs through `log_str`/`log_u64`.

## 6. Concurrency assumptions

All `AudioOpsV1` callbacks take one module-local spin lock before touching the
codec, the 8237 channel or the ring state. `release` runs under the same lock:
a callback that starts afterwards observes `ready == false` and returns
without touching the freed DMA buffer. The kernel copies the ops table out of
its registry before invoking callbacks, so the registry lock is never held
inside driver code. The driver ABI documents that callbacks run with
interrupts disabled; nothing here sleeps.

## 7. Verification performed

Command (no signing key, output outside the repo):

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/cs4231a --name cs4231a \
  --vendor 0x0000 --device 0x0000 --abi-major 3 --caps 0x403 \
  --exports "" \
  --out /tmp/opencode/cs4231a.apdrv --target-dir /tmp/opencode/target-cs4231a
```

(`--caps 0x403` = the requested `CAP_AUDIO` `0x400` plus `CAP_PCI` for
`port_*` and `CAP_DMA_COHERENT` for `dma_*`.)

Result:

```
[OK] /tmp/opencode/cs4231a.apdrv (12795 bytes) text=5342 rodata=581 data=112 bss=2
imports=['dma_free_coherent', 'port_read_u8', 'port_write_u8', 'audio_unregister',
         'log_str', 'dma_alloc_coherent', 'audio_register', 'memcpy', 'memset']
relocs=308 exports=[]
```

Additional read-only inspection of the package confirmed:

- header `APDRV100`, version 3, type `AEGISMOD`, ABI major 3, caps `0x0403`;
- CRC-32 matches the stored checksum (`0x65480931`);
- ABI v3 metadata `APM3`, version 3, size 64, `caps_hi = 0`,
  `match_off = 64`, `match_count = 0` (empty match table by design);
- metadata lifecycle offsets present and inside text:
  `remove = 0x990`, `suspend = 0x994`, `resume = 0x990`,
  `shutdown = 0x990`, `handoff = 0xFFFFFFFF` (identical stubs were merged by
  the compiler);
- entries `driver_init = 0x9D0`, `driver_fini = 0x9A0`,
  `driver_probe = 0x14D8`; `ioctl` absent;
- all 9 imports are in the driver ABI allowlist.

No QEMU boot, no hardware test and no signature verification was possible
here. A QEMU run with `-device cs4231a` on an ISA-capable machine, a staged
signed module and the compiled-in CS4231A backend disabled would be the next
step: expect `CS4231A: PCM sink registered`, a `cs4231a` sink in the audio
facade, and a non-silent WAV capture before claiming playback works.
