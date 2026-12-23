# Intel HDA APDRV module port report

Source: `src/drivers/audio.rs` (the `HdaController` half of the compiled-in
audio facade)
Target: `drivers-modules/hda/` (APDRV ABI v3 module, `aegis64-driver-hda`)

Status: **compiles and packages** as an unsigned ABI v3 APDRV image.
Runtime verification: **none** (no QEMU boot, no hardware). Do not present
the module as working audio until a signed QEMU run proves non-silent
playback.

## 0. Files

| File | Contents |
|---|---|
| `Cargo.toml` | Standalone no_std rlib crate depending on `../sdk`. |
| `src/lib.rs` | HDA port, `AudioOpsV1` table, APDRV entry points. |
| `REPORT.md` | This document. |

No file outside this directory was created or modified; build artifacts
and the packaged image live under `/tmp/opencode/`.

## 1. Ported functionality

| Kernel (`src/drivers/audio.rs`) | Module (`drivers-modules/hda/src/lib.rs`) | Notes |
|---|---|---|
| `HdaController` (global in `static HDA: Spinlock<...>`) | `Dev` + `static mut DEV` | Single controller per module instance, same as `virtio-blk`/`nvme`. A hand-rolled `AtomicBool` spin lock replaces the kernel `Spinlock`. |
| `HdaController::new` | `EMPTY_DEV` | Same default volume (80) and zeroed pointers. |
| `write32/read32/write16/read16/write8/read8` | same helper names | Raw `mmio_base + reg` volatile access replaced by the SDK `Mmio` window (same base+size contract, volatile accessors). |
| `init_hw(bar0)` | `Dev::init_hw()` | Same CRST reset sequence, `STATESTS` codec discovery, CORB/RIRB programming, BDL setup, stream reset and codec verbs. |
| CRST reset + 10 000-spin polls + 50 000-spin codec delay | same | Logic and spin budgets preserved. |
| `STATESTS` codec count (bits 0..14) | same | Same loop, same off-by-one on bit 15 as the kernel. |
| CORB: 1 KiB ring, base/upper, size 0x02, read-pointer reset, write-pointer reset, DMA enable | same | `alloc_coherent` replaced by `dma_alloc`. |
| RIRB: 2 KiB ring, base/upper, size 0x02, write-pointer reset, `RINTCNT` 255, status clear, DMA enable | same | |
| BDL: 1 KiB, two 32 KiB entries with IOC, 64 KiB PCM buffer | same | Same double-buffer layout over the circular buffer. |
| Stream descriptor select (`GCAP` input-stream count, `0x80 + ISS*0x20`) | same | `stream_base` kept; accesses go through a second `Mmio` window of 0x20 bytes. |
| Stream SRST assert/clear polls, CBL, LVI, FMT (44.1 kHz/16-bit/stereo), BDLPL/BDPU | same | |
| Codec node setup (AFG node 1, DAC node 2, pin node 3, power D0, format, stream tag 1, amp gain, pin control) | same `send_verb`/`send_verb16` calls | Same fixed QEMU-style topology assumptions as the kernel. |
| `send_verb_raw` | `Dev::send_verb_raw` | Same CORB write-pointer increment and RIRB read-pointer logic (including reading after the increment), same 20 000-spin timeout returning 0. Added a `SeqCst` fence between the CORB entry store and the `CORBWP` doorbell. |
| `send_verb`, `send_verb16` | same | Verbatim |
| `set_volume(vol)` | `Dev::set_volume` | Clamp to 100, gain = vol*127/100, amp verbs to nodes 2 and 3. |
| `start_stream` | `Dev::start_stream` | Same stream-tag-1 + IOCE + RUN register value. |
| `stop_stream` | `Dev::stop_stream` | Same RUN clear and write-position reset. |
| `submit_pcm(&[u8])` | `Dev::submit_pcm` | Same wrap-around copy into the 64 KiB circular buffer, capped at 64 KiB per call, auto-start on first data. |
| `get_stream_position` LPIB read | `Dev::position` | `AudioOpsV1.position`. |
| `pci::enable_bus_mastering` + `find_device` + BAR0 map | `driver_probe(handle)` | PCI identity from `dev_get_id` (INTEL 8086:2668/27D8/284B/293E or class 04/03), BAR0 from `dev_get_bar`, `mmio_map` for the 16 KiB register window, SDK `enable_bus_mastering`. |
| `HDA.lock().init_hw(...)` and readiness | `driver_probe` | Errors logged, DMA released, negative status returned. |

Registration path:

| Kernel | Module |
|---|---|
| `driver_audio_register` / `audio_register` import | `audio_pcm_register(&AUDIO_OPS)` in `driver_probe`, slot kept in `Dev::slot` |
| `driver_audio_unregister` / `audio_unregister` import | `audio_pcm_unregister(slot)` in `driver_fini` / `apdrv_remove` |
| Kernel facade's `AudioOpsV1` callbacks | `hda_audio_probe`, `hda_submit_pcm`, `hda_start`, `hda_stop`, `hda_set_volume`, `hda_get_volume`, `hda_is_streaming`, `hda_position`, `hda_quiesce`, `hda_release` |

`audio_pcm_register` is called from `driver_probe` (the module's
initialisation path for a bound device), not from `driver_init`: the kernel
`audio_register` invokes the table's `probe` callback and rejects the table
when it returns nonzero, so the controller must be online before the ops
table can be registered. `driver_init` is a no-op, like the other APDRV
modules.

Added by the port (not in the kernel driver):

- `Dev::release`: stop stream, stop CORB/RIRB, mask `INTCTL`, put the
  controller back into CRST reset, free all four DMA allocations and clear
  the device state. Idempotent (`mmio` is cleared).
- `quiesce`/`release` ops callbacks so `audio_unregister` tears the
  hardware down.
- `driver_fini`/`apdrv_remove` unregister the sink and release as a
  fallback.
- Allocation-failure cleanup: the kernel `init_hw` leaks earlier DMA
  allocations when a later one fails; the module's probe calls `release` on
  every error path.

## 2. Required kernel services (as packaged)

Declared capabilities: `CAP_AUDIO | CAP_MMIO | CAP_PCI | CAP_DMA_COHERENT`
(header caps `0x407`).

| Import | Capability | Use |
|---|---|---|
| `dev_get_loc`, `dev_get_id`, `dev_get_bar` | PCI | Identity/class check, bus/slot/func for bus mastering, BAR0 MMIO address |
| `pci_enable_bus_mastering` | PCI | DMA ownership |
| `mmio_map_range` | MMIO | Identity-map BAR0 (16 KiB) |
| `dma_alloc_coherent`, `dma_free_coherent` | DMA_COHERENT | CORB, RIRB, BDL, 64 KiB PCM buffer |
| `audio_register`, `audio_unregister` | AUDIO | Publish/detach the PCM sink |
| `log_str` | - | Diagnostics |
| `memcpy`, `memset` | - | Emitted for the PCM copy and DMA buffer zeroing |

No IRQ, firmware, DMA-map or port-I/O imports are used. The driver is
polled, exactly like the kernel original (which also never enables HDA
interrupts). All imports are in the packager allowlist and in the kernel
ksym contract.

## 3. What must remain in the kernel boot core

The compiled-in HDA path stays the boot audio path and cannot be replaced
by this module yet:

1. `drivers::audio::init()` runs at `src/main.rs:198`, before
   `kernel::apdrv::init()` at `src/main.rs:208`. By the time this module
   probes, the compiled-in driver has already reset and configured the
   controller and started CORB/RIRB.
2. There is no audio handoff in the kernel: `driver_model::set_boot_core` is
   not used for audio, and the facade has no "repoint sink" operation. The
   module therefore **declines** a controller whose rings are running
   (`GCTL.CRST` set and `CORBCTL`/`RIRBCTL` DMA enable set) instead of
   resetting it and destroying live playback.
3. Consequently, on a machine where the compiled-in HDA driver came up, the
   module does not bind. It can only bring up a controller the boot core
   did not claim (or left with the rings stopped after a failed init).
4. The module exports no `apdrv_handoff` (metadata offset `0xFFFFFFFF`);
   there is nothing safe to hand off to.

A blind "reset and re-init anyway" takeover was deliberately rejected: the
kernel `HDA` object would keep pointers to the CORB/RIRB/BDL/PCM rings that
the module's `release` frees on unload, and the facade would fall back to a
use-after-free if the module were ever unregistered.

## 4. Missing handoff pieces (out of scope here)

For the module to take over HDA from the boot core:

1. Mark the HDA PCI device boot-core in the device model so
   `APDRV_PROBE_TAKEOVER` can succeed.
2. Quiesce and release the kernel `HDA` controller: stop stream, rings,
   reset, free its CORB/RIRB/BDL/PCM DMA.
3. Repoint the audio facade at the module sink atomically (or let the
   module register before the compiled-in path claims the device).
4. Drain in-flight PCM submissions before the reset.
5. Wire `apdrv_handoff` and the takeover flag in the module metadata.

## 5. Known limitations of the port

- One controller and one output stream per module instance
  (`AudioOpsV1` callbacks have no context pointer).
- Fixed 44.1 kHz/16-bit stereo format; no rate negotiation, no capture.
- Fixed codec topology (AFG 1, DAC 2, pin 3), same as the kernel driver; no
  codec/widget tree walk, jack detection or per-channel mute.
- Volume is 0-100 (kernel HDA convention), not the 0-255 range some
  backends use.
- Polled only; no MSI/MSI-X even though the SDK could allocate one.
- Spin budgets are not time-calibrated (same as the kernel's loops).
- `CORBWP`/`RIRBWP` handling and the RIRB read-after-increment are kept
  verbatim from the kernel, quirks included.
- The module assumes identity-mapped coherent DMA, like the kernel driver.
- Power lifecycle ops (`apdrv_suspend`/`resume`/`shutdown`) are stubs.

## 6. Verification performed

Environment: `x86_64-unknown-none` target, `rustc 1.100.1`, cross-built from
the Termux host.

1. Clean crate build (also run by the packager):

   ```
   RUSTFLAGS="-C relocation-model=static -C code-model=small -C panic=abort \
     -C debuginfo=0 -C codegen-units=1" \
   CARGO_TARGET_DIR=/tmp/opencode/target-hda-check \
   cargo build --manifest-path drivers-modules/hda/Cargo.toml \
     --target x86_64-unknown-none --release
   ```

   Result: `Finished release profile` - no warnings, no errors.

2. Package (unsigned; no sign or no key was used or touched):

   ```
   python3 scripts/build_driver_apdrv.py --crate-dir drivers-modules/hda \
     --name hda --vendor 0x8086 --device 0x2668 --abi-major 3 --caps 0x407 \
     --exports "" --out /tmp/opencode/hda.apdrv \
     --target-dir /tmp/opencode/target-hda
   ```

   Result:

   ```
   [OK] /tmp/opencode/hda.apdrv (11212 bytes) text=4243 rodata=705 data=144
   bss=1 imports=['dma_free_coherent', 'audio_unregister', 'dev_get_id',
   'dev_get_loc', 'dev_get_bar', 'log_str', 'mmio_map_range',
   'pci_enable_bus_mastering', 'dma_alloc_coherent', 'audio_register',
   'memcpy', 'memset'] relocs=270 exports=[]
   ```

   `sha256 518621fed94cb5546da76a906f127d3484ffbb0955318e8284abaa56f487417c`.

3. Header/metadata inspection of the packaged image:

   - magic `APDRV100`, container version 3, type `AEGISMOD`, name `hda`
   - ABI major **3**, caps **0x407**, target **8086:2668**
   - `ApdrvMetaV3`: magic `APM3`, version 3, size 64, `caps_hi` 0,
     match table at rodata offset 64 with 5 entries
   - match entries: `8086:2668`, `8086:27D8`, `8086:284B`, `8086:293E`
     (vendor+device), and PCI class `04/03` (CLASS|SUBCLASS)
   - lifecycle ops patched for remove/suspend/resume/shutdown; handoff
     absent (`0xFFFFFFFF`)

Not verified: loading, binding, codec enumeration, CORB/RIRB command
round-trips, or PCM playback. Those need a signed image and QEMU/hardware,
which this task excludes.
