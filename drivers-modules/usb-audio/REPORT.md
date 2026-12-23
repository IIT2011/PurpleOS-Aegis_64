# USB Audio Class 1 driver module - port report

APDRV ABI v3 driver module for Purple OS / Aegis64, porting the kernel USB
Audio Class 1 playback driver (`src/drivers/audio_usb.rs`) onto the module
surface.

**Status: compile and package verified, runtime unverified (T0).** No QEMU or
hardware run was possible in this environment; nothing below claims runtime
evidence. The transport dependency in section 5 means the module cannot drive a
UAC1 function in the current ABI at all - it stays inert instead of pretending
otherwise.

## 1. Deliverables

| File | Contents |
|---|---|
| `drivers-modules/usb-audio/Cargo.toml` | `no_std` rlib crate, depends on `aegis-driver-sdk` (`../sdk`) |
| `drivers-modules/usb-audio/src/uac1.rs` | UAC1 configuration-descriptor parser (pure `core`, host-testable) |
| `drivers-modules/usb-audio/src/lib.rs` | Driver state, class requests, isochronous staging, `AudioOpsV1` static, APDRV entry points |
| `drivers-modules/usb-audio/REPORT.md` | This document |

Nothing outside `drivers-modules/usb-audio/` was modified.

## 2. Source references

| Purpose | Source |
|---|---|
| UAC1 protocol, descriptor parse, PCM staging | `src/drivers/audio_usb.rs` |
| Audio backend contract | `src/drivers/audio_backend.rs` |
| Module audio routing / `AudioOpsV1` | `src/drivers/audio.rs` |
| xHCI host, isochronous engine, USB audio transport | `src/drivers/usb.rs` |
| ABI / SDK | `docs/DRIVER_ABI.md`, `docs/AUDIO_DRIVERS.md`, `drivers-modules/sdk`, `drivers-modules/virtio-blk`, `drivers-modules/pcspk`, `drivers-modules/es1370` |
| Specs | USB Audio Device Class 1.0, xHCI 1.2 |

## 3. What was ported

- **UAC1 descriptor parsing** (`parse_uac1`): AudioControl interface discovery,
  Feature Unit selection (streaming-fed first, then output-fed, then first
  with volume, then first with mute), streaming Input Terminal and Output
  Terminal tracking, Type I PCM format parsing (channels, subframe size, bit
  resolution, discrete rate list or continuous low/high range), isochronous
  OUT endpoint selection, CS endpoint sampling-frequency attribute. The parser
  requires 48 kHz, 16-bit, stereo playback.
- **Class requests**: interface `SET_INTERFACE` for the streaming alternate
  setting (alt 0 then alt 1), endpoint sampling-frequency `SET_CUR`
  (`0x0100`, 24-bit little-endian 48000), Feature Unit mute/volume
  `SET_CUR`/`GET_MIN`/`GET_MAX`.
- **PCM staging**: a 16-frame coherent ring, one isochronous TD per service
  interval, frame ownership tracked through the host completion counter,
  ring-full backpressure with a stall counter, and `fence(SeqCst)` before a
  buffer is handed to the controller.
- **Volume mapping**: 0-255 user volume mapped onto the Feature Unit's
  `[min, max]` range; volume 0 also mutes.
- **Position**: completed isochronous TDs since stream start multiplied by the
  frame size.
- **`AudioOpsV1` sink**: `probe`, `submit_pcm`, `start`, `stop`, `set_volume`,
  `get_volume`, `is_streaming`, `position`, `quiesce`, `release`, registered
  through `audio_pcm_register` from `driver_init` (`CAP_AUDIO`).

Not ported, with reasons:

| Kernel code | Treatment |
|---|---|
| xHCI isochronous engine (`isoc_xfer_inner`, event folding, ring/uframe scheduling) | Owned by the USB host driver; reached through `UsbHostOps` instead (section 5) |
| xHCI device/slot/EP0 ownership | Same |
| `purple_detect::register` | No ABI; a log line is emitted instead |
| `serial::print*` | `log_str` through the SDK |
| Kernel `Spinlock` | Local spinlock (atomic compare-exchange), same as `pcspk`/`usb` |

## 4. Adaptations

| Kernel facility | Module replacement |
|---|---|
| `crate::drivers::usb::{audio_device_count, audio_device_info, audio_copy_descriptors, audio_control, isoc_xfer, isoc_pending, isoc_completed, service_interval_uframes}` | `UsbHostOps` function-pointer table injected by the host owner |
| `crate::drivers::dma::alloc_coherent` | `dma_alloc_coherent` / `dma_free_coherent` imports (`CAP_DMA_COHERENT`) |
| `crate::sync::Spinlock` | Local `Spinlock<T>` |
| `serial::print*` | `log_str` |
| `AudioBackend` static | `AudioOpsV1` static + `audio_register` (`CAP_AUDIO`) |

## 5. The xHCI dependency (why this module cannot own the controller)

A UAC1 function has no registers of its own. Everything the class driver does
goes through the xHCI host controller that enumerated it:

- the device slot and EP0 ring for `SET_INTERFACE`, sampling-frequency and
  Feature Unit requests,
- the isochronous endpoint ring, TRB scheduling and completion events for PCM,
- the cached configuration descriptor.

That controller is already owned by another driver - `drivers-modules/usb/`
in a modular system, or `src/drivers/usb.rs` in the boot core - and it keeps
the slot alive for the class driver (`configure_audio` in `src/drivers/usb.rs`).
Two independent drivers must not touch the same xHCI rings: the owner also
services the keyboard, mass storage and CDC functions on the same controller,
and APDRV has no arbitration, no shared-memory handoff and no hotplug
notifications.

APDRV ABI v3 offers no way for this module to reach that owner:

- Imports resolve only through the kernel `ksym` table
  (`src/kernel/ksym.rs`) and the packager allowlist
  (`scripts/build_driver_apdrv.py`); neither contains any `usb_*` service.
  The USB host module is a separate APDRV image with no exported call
  surface - modules cannot call each other.
- `CAP_USB` (bit 12) exists in the capability plan but is not accepted by the
  loader (`APDRV_CAPS_SUPPORTED` in `src/kernel/apdrv.rs`), and no USB
  registration/transfer API exists to go with it.
- The ports of the USB stack themselves do not include isochronous endpoints
  (see `drivers-modules/usb/REPORT.md` section 4).

Matching the xHCI PCI function (`0C:03:30`) from this module would therefore
mean fighting the USB driver for the same device and re-initializing rings the
other driver owns - explicitly not done.

**Consequence:** the module is a complete UAC1 class driver, but its transport
is injected, not discovered. `driver_init` calls `audio_pcm_register`; the
sink's `probe` returns `-ENODEV` while no `UsbHostOps` is attached, so the
kernel audio facade refuses the sink and the compiled-in backends keep
serving audio. Once a transport is attached (`usb_audio_attach`), `probe`
enumerates the functions and brings up the first playable path.

What would make the dependency real:

1. A `usb_*` service surface in the driver ABI (enumerate functions, control
   transfer, isochronous submit/complete/pending, service interval), with
   `CAP_USB` accepted and the xHCI owner exporting it; or
2. an in-kernel registration API that lets the xHCI driver hand a UAC1
   function to a class driver (only expressible for compiled-in code, not
   across APDRV images).

## 6. APDRV metadata

- ABI major 3, caps `0x401` = `CAP_DMA_COHERENT | CAP_AUDIO`.
  `CAP_PCI`/`CAP_MMIO` are **not** declared: the module never touches the
  controller's config space or MMIO.
- Match table: empty (no PCI identity; the parent xHCI device belongs to the
  USB driver).
- Lifecycle exports: `apdrv_remove`, `apdrv_suspend`, `apdrv_resume`,
  `apdrv_shutdown`; `apdrv_handoff` absent.
- Imports (7): `dma_alloc_coherent`, `dma_free_coherent`, `log_str`,
  `memcpy`, `memset`, `audio_register`, `audio_unregister`.
- `driver_init` always returns 0: a missing transport is a normal "driver not
  used" condition, not a load failure, so boot never fails because of it.

## 7. Verification performed

Built for `x86_64-unknown-none` (static relocation model, small code model,
`panic=abort`) and packaged with the APDRV tool:

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/usb-audio --name usb-audio \
  --vendor 0x0000 --device 0x0000 \
  --abi-major 3 --caps 0x401 --exports "" \
  --out /tmp/opencode/usb-audio.apdrv \
  --target-dir /tmp/opencode/target-usb-audio
```

Result:

- `cargo build`: success, zero warnings.
- Packaging: `[OK] /tmp/opencode/usb-audio.apdrv (19294 bytes) text=11526
  rodata=656 data=112 bss=72 imports=['dma_alloc_coherent', 'log_str',
  'audio_register', 'audio_unregister', 'dma_free_coherent', 'memset',
  'memcpy'] relocs=324 exports=[]`.
- Header inspection: magic `APDRV100`, version 3, ABI major 3, caps `0x401`,
  metadata `APM3` version 3 size 64, `match_count=0`, lifecycle offsets
  present for remove/suspend/resume/shutdown, CRC-32 verified against the
  payload with the checksum field zeroed.
- No signing key was used; the artifact is unsigned.

Parser checks on the host target (`/tmp/opencode/uac1-check`, includes
`src/uac1.rs` verbatim, synthetic descriptors):

| Check | Result |
|---|---|
| Discrete 48 kHz rate list: interfaces, endpoint, sample-rate control, format, Feature Unit | PASS |
| Continuous 44.1-96 kHz range | PASS |
| Rate list without 48 kHz rejected | PASS |
| Non-isochronous endpoint rejected | PASS |
| Every truncated prefix of a valid descriptor (no panic) | PASS |

## 8. Gaps and limitations

- **Inert without a USB host transport** (section 5): no sink is registered in
  today's ABI.
- **Runtime unverified**: no UAC1 device, QEMU run or hardware evidence.
- **No hotplug**: `probe` runs once at registration; a device plugged in later
  needs a detach/attach cycle.
- **Volume range read once** at probe; no persistence across `release`.
- **One device instance** (the first playable UAC1 path).
- **Unload**: `driver_fini` unregisters the sink, which runs `quiesce` and
  `release` (stop/mute, then free the staging ring). In-flight isochronous TDs
  are owned by the host driver and are not cancelled from here.
- `apdrv_suspend`/`resume`/`shutdown` are thin stubs over the same stop/start
  and unregister paths.
