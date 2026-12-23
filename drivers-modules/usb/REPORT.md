# USB host controller driver module - port report

APDRV ABI v3 driver module for Purple OS / Aegis64, porting the kernel's
USB host controller drivers out of the boot core.

**Status: compile and package verified, runtime unverified (T0).**
No QEMU or hardware run was possible in this environment; nothing below
claims runtime evidence. The transfer/ring logic is a direct port of the
in-kernel drivers listed below, with the adaptations in section 5.

## 1. Deliverables

| File | Contents |
|---|---|
| `drivers-modules/usb/Cargo.toml` | `no_std` rlib crate, depends on `aegis-driver-sdk` (`../sdk`) |
| `drivers-modules/usb/src/lib.rs` | Shared plumbing, xHCI, EHCI and UHCI ports, BOT/SCSI block device, APDRV entry points |
| `drivers-modules/usb/REPORT.md` | This document |

The module is a single `.apdrv` (`usb`) matching PCI class `0x0C` /
subclass `0x03` with prog-if `0x30` (xHCI), `0x20` (EHCI) or `0x00`
(UHCI). No vendor/device IDs are hard-coded; the class match is exactly
what the kernel drivers use.

## 2. Source references

| Controller | Kernel source | Reference spec |
|---|---|---|
| xHCI | `src/drivers/usb.rs` | xHCI 1.2 |
| EHCI | `src/drivers/usb_ehci.rs` | EHCI 1.0 |
| UHCI | `src/drivers/usb_uhci.rs` | UHCI design guide 1.1d |
| Mass storage | `src/drivers/storage/usb.rs` (BOT + SCSI) | USB MSC BOT 1.0 |
| ABI / SDK | `docs/DRIVER_ABI.md`, `docs/DRIVER_EXPANSION_PLAN.md`, `drivers-modules/sdk`, `drivers-modules/virtio-blk` | APDRV ABI v3 |

## 3. What was ported, per controller

### 3.1 xHCI (`PCI_PROG_IF_XHCI`, priority target)

Ported from `src/drivers/usb.rs`:

- Controller discovery/init: CAPLENGTH/HCSPARAMS1/HCCPARAMS1/DBOFF/RTSOFF,
  CNR wait, halt, `HCRST`, max-slots config, 64 KiB MMIO window validation.
- Command ring, event ring and ERST setup for interrupter 0; event-ring
  dequeue/ERDP update; event cycle handling; deferred ("pending") event
  queue so unrelated completions are not dropped.
- TRB ring management (`push`/link TRB/cycle toggle/pending accounting).
- Command execution (`Enable Slot`, `Address Device`, `Evaluate Context`,
  `Configure Endpoint`, `Disable Slot`).
- Device contexts: DCBAA, output context, input context, EP0 ring, EP0
  max-packet refinement from the device descriptor.
- Control transfers (setup/data/status TRB chain), transfer events with
  slot/DCI matching, timeouts.
- Root port handling: `PORTSC` decode, port reset/enable wait, slot
  allocation, descriptor reads (device + full configuration descriptor),
  descriptor-chain validation.
- Endpoint bring-up:
  - HID boot keyboard (interrupt IN): `SET_CONFIGURATION`,
    `SET_PROTOCOL(boot)`, `SET_IDLE` best effort, interrupt ring, report
    buffer, asynchronous completion handling and re-arm.
  - Mass storage (bulk IN/OUT): `SET_CONFIGURATION`, bulk rings,
    `TEST UNIT READY`, `READ CAPACITY(10)`, then registration as a block
    device `usb0` (read and write via SCSI `READ(10)`/`WRITE(10)` through
    the ported BOT transport).
- HID boot report decode (modifier byte + up to six key usages) is logged
  through `log_str`; it is not delivered to the kernel input queue (see
  section 4).

Trimmed relative to the kernel driver: HID mouse/tablet and its report
descriptor parser, isochronous endpoints, USB audio, CDC-ACM, and the
multi-device arrays (one keyboard and one MSC per module instance).

### 3.2 EHCI (`PCI_PROG_IF_EHCI`)

Ported from `src/drivers/usb_ehci.rs`:

- PCI BAR0 mapping, capability/operational register decode, port count.
- BIOS legacy handoff (`USBLEGSUP` semaphores, `USBLEGCTLSTS` disable)
  through the module's PCI config imports.
- Controller halt/reset, async QH list, periodic frame list, DMA page and
  bounce buffers, 32-bit DMA address checks.
- Async control transfers (setup/data/status qTD chains, QH reclamation
  ring), one-shot interrupt IN transfers, periodic interrupt QH for a HID
  boot keyboard.
- Root port power, reset, companion hand-off (low/full speed), address
  assignment, device/configuration descriptor reads, HID boot keyboard
  configuration and report polling (logged).

Not ported: hub/split-transaction support (also absent in the kernel
driver), any class driver beyond the HID boot keyboard.

### 3.3 UHCI (`PCI_PROG_IF_UHCI`)

Ported from `src/drivers/usb_uhci.rs`:

- First I/O BAR discovery (through `dev_get_bar`), port I/O register access
  via the `port_*` kernel imports, Intel legacy-support release register.
- Frame list, QH chain (control -> bulk -> keyboard -> mouse), TD pool,
  control bounce buffer, 32-bit DMA checks.
- Controller stop/start/reset, port detection, port reset.
- Control transfers (setup/data/status TD chains), bulk transfers,
  interrupt IN transfers, TD-chain run/abort/timeout handling, data-toggle
  tracking, endpoint-0 max-packet table.
- Device addressing, descriptor reads, HID boot keyboard/mouse detection
  and polling (reports logged).

Not ported: none of the UHCI host logic was dropped; the class side is
limited to report logging like the other controllers.

## 4. Class drivers: HID, CDC-ACM, USB audio, mass storage

| Class driver | Kernel source | Treatment in this module |
|---|---|---|
| HID keyboard/mouse/tablet | `src/drivers/usb_hid.rs` | **Documented, not ported.** Reports are decoded to the boot report summary and logged. Delivering them needs an input-registration ABI (`input_register`, `CAP_INPUT`) plus a poll/IRQ callback; neither exists in APDRV ABI v3 today. |
| CDC-ACM serial | `src/drivers/usb_serial.rs` | **Documented, not ported.** Needs a console/serial registration API and a polled host adapter. The xHCI kernel driver parses the CDC descriptors; this port logs the interface class and leaves the function unconfigured. |
| USB audio (UAC1) | `src/drivers/usb.rs` (audio sections) | **Documented, not ported.** Needs isochronous endpoints and an audio registration ABI (`audio_pcm_register`, `CAP_AUDIO`); isochronous rings were not ported either. |
| USB mass storage | `src/drivers/storage/usb.rs` | **Ported for xHCI** because ABI v3 already exposes `blk_register`/`blk_unregister` (`CAP_BLOCK`). CBW/CSW, BOT, `READ CAPACITY(10)`, `READ(10)`, `WRITE(10)`, capacity checks and chunking are implemented and the LUN is registered as `usb0` (category USB). |
| Hubs | - | Not implemented (the kernel drivers also lack hub support). |

## 5. Adaptations from kernel code

| Kernel facility | Module replacement |
|---|---|
| `alloc_coherent`/`free_coherent` (`src/drivers/dma.rs`) | `dma_alloc_coherent`/`dma_free_coherent` imports (identity-mapped DMA, zeroed, page-rounded) |
| `serial::print*` | `log_str` through the SDK |
| `Spinlock<T>` | Local `UsbSpinLock` (atomic compare-exchange) |
| `pci::read_config_u32`/`write_config_u32` | `pci_read_config`/`pci_write_config` imports by packed PCI location |
| `pci::enable_bus_mastering` | `pci_enable_bus_mastering` import |
| `mm::vmm::map_mmio_range` | `mmio_map_range` import (64 KiB xHCI/EHCI window) |
| `PciDevice` struct / BAR scan | `dev_get_id`/`dev_get_loc`/`dev_get_bar` imports |
| `pit::delay_ms`, `pit::get_ticks`, `pit::monotonic_nanos` | No timer import is in the APDRV import allowlist: EHCI/UHCI use their own frame counters (`FRINDEX`/`FRNUM`) once running, with bounded spin fallback; UHCI chain timeout uses a spin bound |
| `keyboard::inject_usb_input`, `mouse::handle_byte`, `usb_hid::*` | Report logging only (no input ABI) |
| `block_dev::register` for USB LUNs | `blk_register`/`blk_unregister` (`CAP_BLOCK`) |
| `purple_detect::register` | Logging only |

## 6. Kernel services needed for a complete USB stack

Already available to modules (used by this module): `log_str`, `dma_alloc_coherent`,
`dma_free_coherent`, `pci_read_config`, `pci_write_config`,
`pci_enable_bus_mastering`, `dev_get_id`, `dev_get_loc`, `dev_get_bar`,
`mmio_map_range`, `blk_register`, `blk_unregister`, `port_read_u16`,
`port_write_u16`, `port_write_u32`, `port_write_u8`, `memcpy`, `memset`.

Missing from APDRV ABI v3, needed for the class drivers and for asynchronous
operation (the capability bits exist in the plan but are not accepted by the
loader):

| Service | Needed for | Capability |
|---|---|---|
| USB host/device/class registration (`usb_register_host`, `usb_device`, `usb_class_register`, `usb_submit_urb`-style transfer API), `dev_get_usb_info` | HID, CDC, audio, storage class drivers as modules; hubs | `CAP_USB` (bit 12) |
| `input_register`/`input_unregister` | HID keyboard/mouse delivery | `CAP_INPUT` (bit 9) |
| `audio_pcm_register`/`audio_ctl_register` | USB audio | `CAP_AUDIO` (bit 10) |
| Console/serial device registration | CDC-ACM | none defined yet |
| `irq_alloc_msi`/`irq_alloc_msix`/`irq_register` | Interrupt-driven controllers instead of polling | `CAP_IRQ` (bit 4) |
| Timer/delay import (`pit_get_ticks` exists in the kernel ksym pool but is **not** in the `build_driver_apdrv.py` import allowlist) | Accurate USB reset/power delays | - |
| `dma_map`/`dma_unmap` | IOMMU-backed DMA | `CAP_DMA_MAP` (bit 5) |
| Power-management ops (already in the v3 lifecycle) | suspend/resume of controllers | - |

## 7. What must remain in the kernel boot core (USB-boot scenarios)

A USB-boot image stores the driver module on the very volume the USB stack
must read, so the boot core keeps a minimal polled USB path that the module
later replaces:

- `bootcore_usb`: xHCI first, EHCI second; root hub + one hub level; USB
  BOT mass storage + SCSI `READ(10)` (per `docs/DRIVER_EXPANSION_PLAN.md`
  section 3.1, `live` profile).
- PCI enumeration and BAR assignment, MMIO mapping, the PMM/VMM and the
  coherent-DMA allocator (the module imports these).
- The serial console and the APDRV loader/AegisDetect trust path (the
  module is loaded from AegisFS).
- The block registry and the filesystem stack that mount the root volume
  before any module runs.

Handoff (plan section 3.3): the boot core mounts root, then the module's
`probe` should return `APDRV_PROBE_TAKEOVER` (2) for the boot-core controller,
the kernel quiesces the core path and repoints the block registry entry.
**This module does not request takeover yet**: it returns `PROBE_OK` and is
only usable when the boot core has not bound the device. That is the main
handoff gap, together with the absence of a `handoff` lifecycle export
(`apdrv_handoff` is not defined in this module, so the metadata records
`u32::MAX`).

## 8. Gaps and limitations

- **One controller instance per type per module instance.** A second xHCI,
  EHCI or UHCI controller is declined (`PROBE_NOMATCH`) before its BAR is
  touched.
- **No OHCI** (prog-if `0x10`); it is not in the kernel either.
- **xHCI**: no hubs, isochronous endpoints, HID pointer/tablet, audio or
  CDC configuration; one keyboard and one mass-storage LUN.
- **EHCI**: high-speed devices only; full/low-speed ports are handed to the
  companion controller; no split transactions or hubs.
- **HID/input**: HID reports are only logged. There is no poll callback in the
  ABI, so the interrupt path is drained opportunistically inside other
  transfers (`xhci_wait_for_transfer`); a real input driver needs an
  input-registration API and a periodic hook.
- **No IRQ/MSI**: every controller is polled; event rings are drained by
  the transfer wait loops.
- **Delays**: without a timer import, EHCI/UHCI use frame-counter delays
  once running and a bounded spin before that; this is timing-sensitive on
  real hardware.
- **Unload**: the kernel refuses unload while a device is bound. `fini`
  unregisters the block slot (if any) but does not reset the controllers;
  no interrupt/DMA quiesce is implemented.
- **No runtime power management or hotplug**: `apdrv_suspend`/`resume`/
  `shutdown` are no-op stubs.
- **No MSI-X, no IOMMU domain** usage beyond identity DMA.
- **No SuperSpeed-specific stream/endpoint features** beyond port speed
  handling inherited from the kernel driver.

## 9. Verification performed and next steps

Performed (this environment, x86_64-unknown-none):

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/usb --name usb \
  --desc "USB host controllers (xHCI/EHCI/UHCI) module" \
  --vendor 0x0000 --device 0x0000 \
  --out /tmp/opencode/usb.apdrv \
  --target-dir /tmp/opencode/target-usb \
  --abi-major 3 --caps 0x87 --exports ""
```

Notes on flags: `--abi-major 3` is required (the packager defaults to 2),
`--caps 0x87` declares `DMA_COHERENT | PCI | MMIO | BLOCK` (matching the
`apdrv_module!` caps), and `--exports ""` is required because the module
exports no `net_*` symbols (the packager's default export list would fail).
No signing key was used.

Results:

- `cargo build` for `x86_64-unknown-none` (static relocation model, small
  code model, `panic=abort`): success, zero warnings.
- APDRV packaging: `[OK] /tmp/opencode/usb.apdrv (67444 bytes) text=39172
  rodata=3732 data=5360 bss=0 ... relocs=911`, imports exactly the 18
  allowed symbols listed in section 6 (no core panic symbols, no
  non-allowlisted imports).
- Header inspection (`/tmp/opencode/inspect_usb_apdrv.py`): magic
  `APDRV100`, version 3, ABI major 3, caps `0x87`, metadata magic `APM3`
  version 3 size 64, `match_count=3` with entries
  `(class 0x0C, subclass 0x03, prog-if 0x30/0x20/0x00)` on the PCI bus.

Next verification steps (not runnable here):

1. **QEMU xHCI**: `-device qemu-xhci -device usb-storage,drive=...` with the
   module staged in `/System/Drivers/`; expect `USB: xHCI USB 3.0 Host
   Controller online`, mass-storage capacity log, and a block read of
   `usb0` matching a known image hash.
2. **QEMU EHCI/UHCI**: `ich9-usb-ehci1` / `ich9-usb-uhci1` with
   `usb-kbd`; expect controller-online logs and HID boot report logs.
3. **Negative**: unbind/missing device, second controller declined,
   block registration when no LUN is present.
4. **HIL (T2)**: real xHCI laptop with USB keyboard and stick, then a
   handoff test (boot core -> module takeover) once the takeover path
   exists.

## 10. APDRV metadata summary

- ABI major 3, caps `0x87`.
- Match table: PCI class `0x0C`, subclass `0x03`, prog-if `0x30`/`0x20`/`0x00`.
- Lifecycle exports: `apdrv_remove`, `apdrv_suspend`, `apdrv_resume`,
  `apdrv_shutdown` (no-op stubs); `apdrv_handoff` absent.
