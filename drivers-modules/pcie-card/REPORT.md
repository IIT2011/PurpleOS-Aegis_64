# `drivers-modules/pcie-card` — what should this module actually be?

Status: design analysis only. No crate is provided (see §6).
Verification: none. This report is based on reading the source tree; nothing was
built, booted, or run against hardware or QEMU. No hardware verification is
possible in this environment.

## 1. Summary

"PCIe add-on storage card" is a **form factor**, not a controller. The card
plugged into a PCIe slot presents an endpoint whose programming interface is
NVMe, AHCI (SATA), a SCSI/SAS HBA, virtio, or a vendor RAID interface. Each of
those is already (or should be) its own driver, matched by **class/subclass/
prog-if**, not by "it is a card".

Therefore a `pcie-card` module has no distinct storage responsibility to own:

- If it matches broadly (`class 0x01`, mass storage), it duplicates or shadows
  the endpoint drivers and breaks the one-driver-per-device rule.
- If it matches nothing in particular, what remains is generic PCIe bus
  plumbing (hotplug, power, error handling), which is port/root-complex work,
  belongs in the kernel, and is not expressible in the current driver SDK.

**Recommendation: no crate. Keep this directory as documentation.** The rest of
this report explains why and records where the genuinely PCIe-specific work
should live instead.

## 2. What the OS already does

Discovery is generic PCI, not PCIe-specific:

- `src/drivers/pci.rs` scans configuration space (ECAM/MCFG when firmware
  publishes it, CF8/CFC otherwise), records vendor/device, class/subclass/
  prog-if, BARs and IRQ line, and exposes `for_each_device` / `find_device`.
  It has no PCIe capability parsing at all: no Express capability (ID 0x10),
  no link/ASPM control, no slot capabilities, no AER, no SR-IOV.
- Storage binding is a class match in `src/kernel/storage.rs`:

  ```rust
  let result = match (device.class_id, device.subclass_id, device.prog_if) {
      (1, 6, 1) => ahci::probe(device),   // SATA AHCI
      (1, 8, 2) => nvme::probe(device),   // NVMe
      _ => return,
  };
  ```

- Endpoint drivers in `src/drivers/storage/`: `nvme.rs`, `ahci.rs`,
  `ata_pio.rs`, `atapi.rs`, `virtio_scsi.rs`, `sd.rs`, `sdhci.rs`, `usb.rs`,
  `floppy.rs`. A plug-in NVMe card is served by `nvme.rs`; a SATA card by
  `ahci.rs`; a SAS/SCSI HBA has no full driver yet, and its correct identity
  would still be SCSI/SAS, not "PCIe card".

The same class numbers appear in the PCI inventory naming in
`src/drivers/pci.rs` (`(0x01, 0x08, 0x02) => "NVMe Controller"`,
`(0x01, 0x06, 0x01) => "SATA AHCI Controller"`, `(0x01, _, _) => "Mass Storage
Controller"`).

## 3. What the module ABI allows

From `docs/DRIVER_ABI.md` and `drivers-modules/sdk/src/lib.rs`:

- Modules match on a table of `ApdrvMatchV3` entries with flags `any`,
  `vendor`, `device`, `class`, `subclass`, `prog_if`, `acpi_hid`. The match bus
  field is `1 = PCI`; other bus kinds are design-only. There is no "form
  factor" or "slot" match dimension.
- Probing is specificity-ordered (exact vendor+device > partial > wildcard),
  and one driver binds a device (`docs/DRIVER_ABI.md` lifecycle step 5,
  `docs/DRIVER_EXPANSION_PLAN.md` §4.3).
- Modules can read/write config space, get BARs, map MMIO, allocate MSI/MSI-X
  vectors, register IRQ handlers, map DMA, register block devices, and request
  signed firmware. That is already the complete generic PCIe endpoint surface.
- Capability bits 8–15 (including `POWER`) are defined but **not accepted** by
  the loader today. There is no hotplug event import, no power-coordinator
  import, and no slot/port register access in the ABI.

Consequence: a module can be an NVMe driver or an AHCI driver over PCIe. It
cannot be a "PCIe card driver" over and above that, because there is nothing
left for it to bind to.

## 4. Why a separate module duplicates or degenerates

Two possible match strategies, both bad:

1. **Broad class match** (`(0x01, *, *)` or vendor wildcard). It would compete
   with the NVMe/AHCI modules for the same function. Specificity ordering means
   it only wins where no specific driver exists, i.e. it becomes a fallback
   that can do nothing useful (it does not know the controller's registers).
   At worst it binds a device before the real driver and blocks it.
2. **Narrow vendor/device match for one card.** That is just an NVMe or AHCI
   driver for that controller with a vendor ID attached. It belongs in the
   NVMe/AHCI module's ID table as data, not in a new "card" module.

A third variant, "generic PCIe helper" (walk capabilities, set ASPM, MPS/MRRS,
AER), is not a storage driver and not a device driver at all: every PCIe
endpoint has those registers, so matching a storage card makes no sense. It
would be a library or kernel service.

## 5. The genuinely PCIe-specific responsibilities, and where they belong

These are real gaps, but they are **port/root-complex** features, not add-on
card features:

| Responsibility | Whose hardware | Can a module express it today? | Correct home |
|---|---|---|---|
| Hotplug (presence detect, attention button, power indicator, slot power) | Downstream port / slot in the bridge, not the card endpoint | No — no hotplug import, no port register access, no `POWER` cap accepted | Kernel PCIe port services (`src/drivers/pci.rs` or a new `pcie.rs`), plus ABI work (`docs/DRIVER_EXPANSION_PLAN.md` §4.7, Wave 6 "PCIe hotplug") |
| Power management (D-states, ASPM, L1 substates) | Shared: endpoint has PM capability, port controls ASPM | Partly — `apdrv_suspend/resume` ops exist but are only stored on the module record; no power coordinator calls them yet | Kernel power coordinator; per-endpoint drivers implement their own suspend/resume semantics |
| AER (error reporting/recovery) | Root port and endpoint | No | Kernel PCIe services |
| Link training, bandwidth, MPS/MRRS policy | Port/root complex | No | Kernel enumeration policy |
| SR-IOV / ATS / PRI | Capability-dependent | No | Kernel services |
| Option ROM, VPD, firmware update | Endpoint | VPD readable via config space; no structured API | Kernel utility or per-endpoint driver |

The `BUS_PCIE` category (337 in `docs/DRIVER_CATEGORIES.md`) exists, but the
category registry describes *what a driver is for*; it does not create a device
class. A future PCIe port-services module would be a bridge/port driver, and
even then the ABI would first need hotplug/power imports and a port-level match
dimension.

## 6. Recommendation

1. **Do not create a `pcie-card` crate.** There is no distinct responsibility
   that the SDK can express. Creating one would either duplicate the NVMe/AHCI/
   SCSI drivers or produce an inert wildcard module.
2. Storage support for add-on cards should be grown where the endpoint lives:
   - NVMe: `src/drivers/storage/nvme.rs` today; a future NVMe APDRV module
     (`docs/DRIVER_EXPANSION_PLAN.md` Wave 2).
   - AHCI/SATA: `src/drivers/storage/ahci.rs`; future AHCI module.
   - SAS/SCSI HBA: a new SCSI/SAS endpoint driver, not a PCIe-card driver.
   - Virtual cards: `virtio-blk` / `virtio-scsi`.
3. If PCIe-specific work is wanted, scope it as **kernel PCIe port services**
   (hotplug, power, AER) plus the matching ABI extension, and document it in
   the driver expansion plan. It is not a storage module and should not be
   filed under a card form factor.
4. Keep this directory as a pointer so the next person asking "where is the
   PCIe storage driver?" lands on the class-based answer.

## 7. References

- `src/drivers/pci.rs` — PCI/PCIe discovery, config access, `set_power_state`
- `src/kernel/storage.rs` — class-based storage probing
- `src/drivers/storage/` — `nvme.rs`, `ahci.rs`, `ata_pio.rs`, `atapi.rs`,
  `virtio_scsi.rs`, `sd.rs`, `sdhci.rs`, `usb.rs`, `floppy.rs`
- `docs/DRIVER_ABI.md` — ABI v3 match table, capabilities, lifecycle ops
- `docs/DRIVER_EXPANSION_PLAN.md` §4.3 (binding), §4.7 (power/hotplug),
  Wave 2 (storage), Wave 6 (PCIe hotplug)
- `drivers-modules/sdk/src/lib.rs` — match builders, `pci_find_capability`,
  MSI/MSI-X, DMA, block ops
- `drivers-modules/virtio-blk/src/lib.rs` — module template
- `docs/DRIVER_CATEGORIES.md` — `BUS_PCIE` (337), `POWER_PM` (593),
  `REMOVABLE_HOTPLUG` (1030)
