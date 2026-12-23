# Boot Core Design: the in-kernel read path

**Status:** design plus one compiled kernel module (`src/drivers/storage/boot_reader.rs`).
The boot path is **not wired in yet** — this change is not allowed to modify
`src/main.rs` or `src/kernel/storage.rs`. No hardware verification was performed.
**Date:** 2026-12-22
**Scope owner:** boot-core storage refactor (subagent track), concurrent with the
per-driver APDRV ports under `drivers-modules/`.

This document is the concrete answer to the residency rule in
`docs/DRIVER_EXPANSION_PLAN.md` §3.1:

> The compiled-in code is not a driver. It is *boot machinery*: enough polled
> I/O to mount the root volume once, after which the corresponding full module
> takes over the hardware (handoff) and the boot core becomes inert.

`src/drivers/storage/boot_reader.rs` is that machinery's read-only gate.

---

## 1. What already exists, and where

### 1.1 Boot order today

The storage subsystem is brought up in one place, before modules can load:

| Step | Code | Effect |
|---|---|---|
| 1 | `src/main.rs:143` | `kernel::storage::init()` probes block devices **and mounts the system volume** in the same function |
| 2 | `src/main.rs:144-147` | `virtio_scsi`, `floppy`, `atapi`, `sdhci` initialize **after** the mount |
| 3 | `src/main.rs:148-152` | `fs_registry::init()`; boot milestone recorded only if mounted |
| 4 | `src/main.rs:155-158` | trust policy runs, then the volume is switched to read-write |
| 5 | `src/main.rs:159-161` | `accounts::init()`; `halt_boot("required system volume is unavailable")` at `src/kernel/accounts.rs:30` if there is no volume |
| 6 | `src/main.rs:182-186` | USB (xHCI, UHCI, EHCI, HID, serial) initializes **after** the mount |
| 7 | `src/main.rs:208` | `kernel::apdrv::init()` loads the signed driver modules from the mounted volume |

`src/kernel/storage.rs:74-189` is the whole boot storage path:

- legacy ATA identify + register (`src/kernel/storage.rs:79-93`, devices declared at
  `src/kernel/storage.rs:10-15`);
- PCI scan dispatching only AHCI (`(1,6,1)`) and NVMe (`(1,8,2)`)
  (`src/kernel/storage.rs:95-105`);
- a hard-coded "USB mass storage and SD block I/O unavailable" message
  (`src/kernel/storage.rs:106`);
- GPT scan and AegisFS mount across registered devices
  (`src/kernel/storage.rs:108-179`, mount call at `src/kernel/storage.rs:135`);
- degraded path when nothing mounts (`src/kernel/storage.rs:181-188`).

Consequence: **today the only controllers that can be the boot volume are ATA PIO,
AHCI and NVMe** — not because of a policy check, but because everything else
registers after the mount (`virtio_scsi` at `src/main.rs:144`, `sdhci` at
`src/main.rs:147`, USB at `src/main.rs:182`). `src/drivers/storage/sd.rs:47-53`
is a placeholder that returns `BLOCK_DEV_ERR_IO` for any real read.

### 1.2 How modules and the mount interact

APDRV modules are loaded from the mounted volume (`src/main.rs:208`). Discovery
lists `/System/Drivers` (`src/kernel/apdrv.rs:370-381`), each file is read through
the VFS (`src/kernel/apdrv.rs:465-480`), and VFS reads go back through
`kernel::storage::with_fs` (`src/fs/vfs.rs:618`, `src/fs/vfs.rs:701`,
`src/kernel/storage.rs:207-245`), which remounts the AegisFS engine around every
call. The boot volume must therefore stay readable **after** mount, through the
whole APDRV load, not just during the initial GPT/AegisFS probe.

Modules can register block devices through `blk_register`
(`src/drivers/block_dev.rs:593-645`); the registry records module ownership
(`src/drivers/block_dev.rs:46-59`) and runs `quiesce`/`release` on unregister
(`src/drivers/block_dev.rs:650-695`).

### 1.3 Handoff plumbing that exists vs. what does not

Exists:

- `DeviceRecord.boot_core` and `takeover_device()`
  (`src/kernel/driver_model.rs:36-40`, `src/kernel/driver_model.rs:155-171`);
- probe result `APDRV_PROBE_TAKEOVER` and the `takeover` metadata flag
  (`src/kernel/apdrv.rs:134-138`, `src/kernel/apdrv.rs:1591-1602`);
- the kernel calls the module's `apdrv_handoff(handle)` before committing a
  takeover (`src/kernel/apdrv.rs:1595-1599`, commit at
  `src/kernel/apdrv.rs:1616-1627`);
- the module block ops table has `quiesce`/`release` hooks
  (`src/drivers/block_dev.rs:503-520`).

Does **not** exist yet:

- nothing ever calls `driver_model::set_boot_core()`
  (`src/kernel/driver_model.rs:228-237` is dead code today), so no device is
  takeover-eligible;
- no driver module exports `apdrv_handoff` (the reference `virtio-blk` module
  exports remove/suspend/resume/shutdown at `drivers-modules/virtio-blk/src/lib.rs:628-650`
  but no handoff; its ops table has `quiesce: None, release: None` at
  `drivers-modules/virtio-blk/src/lib.rs:459-475`);
- the block registry has no "replaceable boot-core entry" concept and no
  repoint operation; takeover only flips `bound_module` in the device model
  (`src/kernel/driver_model.rs:168-169`), not the mounted device.

The boot reader in this change is the piece that makes "boot path goes inert"
representable: `BootReader::retire()` turns every later read into
`BootReadError::Inert`.

---

## 2. The boot read path contract

`src/drivers/storage/boot_reader.rs` is a bounded, fail-closed, read-only cursor
over one already-registered block device.

### 2.1 Interface

| Item | Purpose |
|---|---|
| `trait BootRead` | `block_size`, `total_blocks`, one `read_blocks` call. Implemented for `&mut dyn BlockDevice`, so the boot mount path can pass the device it already holds. |
| `BootReader::open(source, caps)` | Validates geometry and caps **once**; the device is never re-probed. |
| `BootReader::read(lba, buf)` | Exactly one controller request. Returns bytes read or an error. |
| `BootReader::readable_bytes()` | Bytes still readable: device capacity clamped by the remaining boot budget; 0 once failed or retired. |
| `BootReader::readable_blocks()` | Same, rounded down to whole blocks. |
| `BootReader::retire()` | Permanently stops serving reads after handoff. |
| `open_registry(slot, caps)` | Opens over a fixed block-registry slot for paths that do not already hold a device reference. |

### 2.2 Limits

| Constant | Value | Rationale |
|---|---|---|
| `MAX_BOOT_SECTOR_BYTES` | 4096 | Largest logical sector accepted; covers ATA/AHCI/NVMe/SDHCI/USB MSC. |
| `MAX_BOOT_REQUEST_BYTES` | 4096 | One page per request; no request can span more than one DMA bounce buffer. |
| `MAX_BOOT_TOTAL_BYTES` | 16 MiB | Mount metadata plus signed module bundles; `APDRVB_MAX_BUNDLE_SIZE` is 4 MiB (`src/kernel/apdrv.rs:430`) and a bundle may hold up to 256 members (`src/kernel/apdrv.rs:432`), so the budget is deliberately generous but finite. |

`BootCaps` can only lower these values: `BootCaps::validate()` rejects zero and
rejects anything above the hard ceilings (`BootReadError::InvalidCaps`).

### 2.3 Invariants enforced in code

- **Single request:** `read_once` makes exactly one `read_blocks` call; there is
  no queue and no batching.
- **Polled completion:** the controller owns the completion wait. It is already
  polled everywhere: AHCI waits on `CI`/`IS`/`TFD` (`src/drivers/storage/ahci.rs:207-217`),
  NVMe polls the completion phase bit (`src/drivers/storage/nvme.rs:80-95`),
  ATA PIO polls status/DRQ (`src/drivers/storage/ata_pio.rs:41-85`,
  `src/drivers/storage/ata_pio.rs:193-227`), SDHCI polls present state and
  interrupt status (`src/drivers/storage/sdhci.rs:365-380`). The boot reader
  registers no interrupt and allocates no DMA.
- **No write path:** there is no write, flush, erase or trim method, and no
  `BlockDevice` implementation (which would require `write_blocks`).
- **No hotplug:** `RegistrySource` snapshots slot and geometry at open; there is
  no rescan. A vanished device makes the next read fail.
- **Fail-closed:** every error poisons the reader; later calls return
  `Poisoned`. After `retire()`, calls return `Inert`.
- **Bounds before I/O:** alignment, request size, LBA range and remaining budget
  are all checked before the controller is touched.

Unit tests for caps, bounds, poisoning and retirement are included under
`#[cfg(test)]`; the target check does not run them.

---

## 3. Per-controller split

The columns are: what the kernel keeps for boot, what the module takes over, and
what state the module needs at handoff. The boot reader always sits in front of
the kept read path; the module never shares registers or DMA with it.

### 3.1 AHCI (SATA)

**Today:** `ahci::probe` maps BAR5, enables bus mastering, performs the
BIOS/OS handoff, enables the HBA and walks every implemented port
(`src/drivers/storage/ahci.rs:64-101`). Each port allocates a 2-page command
list/FIS/PRDT bounce area, starts the engines, runs IDENTIFY and registers a
`BlockDevice` (`src/drivers/storage/ahci.rs:104-149`,
`src/drivers/storage/ahci.rs:96`). Command submission builds one command slot,
polls completion and checks `CI`, port errors, task-file errors and the PRDT
residue (`src/drivers/storage/ahci.rs:175-220`). Read/write/flush are at
`src/drivers/storage/ahci.rs:241-299`.

| Stays in kernel (boot core) | Moves to the AHCI module |
|---|---|
| BAR5 map and bus-master enable (`ahci.rs:65-66`) | Multi-port enumeration and per-port devices (`ahci.rs:77-99`) |
| BIOS/OS ownership handoff (`ahci.rs:67-72`) | NCQ, port multiplier, hotplug |
| One port, one command slot (`ahci.rs:104-149`) | Interrupts, MSI/MSI-X, error recovery |
| IDENTIFY geometry (`ahci.rs:151-173`) | Writes, flush, TRIM |
| Polled `READ DMA EXT` only (`ahci.rs:175-220`, `:241-262`) | Full `BlockDevice` registration for data disks |

**Handoff state needed by the module:** the HBA BAR/PCI location, the port
number, the negotiated capacity/sector size, and confirmation that the boot port
engines are stopped (`ahci.rs:105-116`) and the boot DMA page is no longer
referenced (`ahci.rs:139-145`). The module must re-init the port, not inherit the
boot command list.

### 3.2 NVMe

**Today:** `nvme::probe` maps BAR0/1, enables bus mastering, checks CAP for 4 KiB
pages, masks interrupts (`INTMS`), disables the controller and allocates 5 pages
(`src/drivers/storage/nvme.rs:122-177`). `init` sets up the admin queue, enables
the controller, waits for ready, identifies the first active namespace and its
LBA format, then creates one I/O CQ/SQ pair (`src/drivers/storage/nvme.rs:199-262`).
Submission writes one command, rings the doorbell and polls the completion
phase (`src/drivers/storage/nvme.rs:65-107`). Reads are 4 KiB-chunked copy-outs
(`src/drivers/storage/nvme.rs:305-321`).

| Stays in kernel (boot core) | Moves to the NVMe module |
|---|---|
| Controller enable/disable, admin queue (`nvme.rs:142-148`, `:201-216`) | Multi-queue, queue depth tuning |
| First active namespace + geometry (`nvme.rs:224-249`) | Namespace management, admin passthrough |
| One I/O queue pair (`nvme.rs:250-260`) | MSI-X, interrupts, completions by IRQ |
| Polled 4 KiB reads (`nvme.rs:65-107`, `:305-321`) | Writes, flush, TRIM, reset recovery, hotplug |

**Handoff state needed:** PCI location, namespace ID, sector size, capacity, and
a controller that the boot path has disabled cleanly (wait `CSTS.READY == 0`,
`nvme.rs:161-165`) or whose queues the module resets. The module must not reuse
the boot DMA pages.

### 3.3 IDE / ATA PIO

**Today:** `AtaDevice` is a public struct with public geometry fields
(`src/drivers/storage/ata_pio.rs:12-20`). `identify()` issues IDENTIFY and reads
256 words (`src/drivers/storage/ata_pio.rs:87-151`), capping at LBA28
(`src/drivers/storage/ata_pio.rs:10`, `:144`). `read_blocks` issues LBA28
`READ SECTORS`, polls DRQ and copies one sector of PIO words per iteration
(`src/drivers/storage/ata_pio.rs:171-231`). Writes and cache flush are
`src/drivers/storage/ata_pio.rs:233-341`. Four channel/device slots are
registered at boot (`src/kernel/storage.rs:10-15`, `:79-93`).

| Stays in kernel (boot core) | Moves to the IDE/ATA module |
|---|---|
| One channel, one drive IDENTIFY (`ata_pio.rs:87-151`) | All four slots, slave handling |
| 512-byte LBA28 `READ SECTORS` (`ata_pio.rs:171-231`) | LBA48, writes, flush, ATAPI (already separate at `src/drivers/storage/atapi.rs:615`) |
| Bounded status/DRQ polling (`ata_pio.rs:41-85`) | Mode setting, error recovery |

**Handoff state needed:** I/O base, control base, master/slave, capacity. There
is no DMA to release; the module just re-identifies. This is the simplest
handoff and the best first test case.

### 3.4 SCSI (virtio-scsi)

**Today:** the driver is a full polled SCSI host: virtio-pci transport, control
and request queues, REPORT LUNS/INQUIRY/READ CAPACITY discovery, READ(10)/
WRITE(10)/SYNCHRONIZE CACHE through a 64 KiB bounce buffer
(`src/drivers/storage/virtio_scsi.rs:1-16`, `:1388-1436`). Completion is a
bounded poll on the used ring (`src/drivers/storage/virtio_scsi.rs:414-470`,
wait at `:459`). It is initialized **after** the boot mount
(`src/main.rs:144`), so it cannot be a root today even though it is a real
polled driver.

| Stays in kernel (boot core, only if the profile makes SCSI bootable) | Moves to the SCSI module |
|---|---|
| Virtio modern transport bring-up, one request queue | Multi-LUN/multi-target scan, event queue/hotplug |
| Polled READ(10) + READ CAPACITY (`virtio_scsi.rs:1458-1470`) | Writes, SYNCHRONIZE CACHE, error recovery |
| One disk, fixed target/LUN | IRQ-driven completions, rescan |

**Handoff state needed:** PCI location, virtio BAR layout, negotiated features,
target/LUN, capacity. Because it runs after mount today, making it bootable is a
separate boot-order change (see checklist). Until then its "boot core" role is
design-only; the boot reader can still gate it like any registry device.

### 3.5 SD (SDHCI)

**Today:** `sdhci::init()` scans PCI and probes every SDHCI host
(`src/drivers/storage/sdhci.rs:171-180`, match at `:182-186`, probe at `:188-227`).
Transfers are polled PIO with interrupts masked (`src/drivers/storage/sdhci.rs:294-302`),
single/multi-block reads through `read_transfer`
(`src/drivers/storage/sdhci.rs:600-636`, `read_blocks` at `:692-713`) and a
128-block per-transfer cap (`src/drivers/storage/sdhci.rs:21`). It also runs
after mount (`src/main.rs:147`). `src/drivers/storage/sd.rs` is a stub
(`src/drivers/storage/sd.rs:47-53`).

| Stays in kernel (boot core, live profile only) | Moves to the SD module |
|---|---|
| Controller reset, card init, one card, 512-byte reads (`sdhci.rs:287-312`, `:600-636`) | Card detect/hotplug, SDIO, tuning, high-speed modes |
| Polled command/data completion (`sdhci.rs:365-380`) | Writes (`sdhci.rs:715-738`), IRQs |
| One registered disk (`sdhci.rs:225`) | Multi-host scan (`sdhci.rs:171-180`) |

**Handoff state needed:** PCI BAR, slot/function, RCA, capacity, and a card in
transfer state. The module must reset and re-init the host; the boot core must
stop issuing commands first.

### 3.6 USB boot (live profile)

**Today:** USB storage only exists behind the full xHCI stack:
`USB_MSC_DEVS` (`src/drivers/usb.rs:294-295`), BOT transfers
(`src/drivers/usb.rs:1950-2009`, `:2620`), registration at
`src/drivers/usb.rs:2009`, host init at `src/drivers/usb.rs:2482` (EHCI
`src/drivers/usb_ehci.rs:1523`, UHCI `src/drivers/usb_uhci.rs:1393`). It runs
after mount (`src/main.rs:182-186`).

| Stays in kernel (live boot core) | Moves to the USB module |
|---|---|
| xHCI first (EHCI second), root hub + one hub level | Full hub tree, hotplug, power switching |
| USB BOT + SCSI READ(10) (`usb.rs:2620`) | UAS, multi-LUN, error recovery |
| One mass-storage device, polled | HID/audio/net/serial classes (`usb.rs:2482` onward) |
| 512-byte sectors, page-sized requests | Interrupts, suspend/resume |

**Handoff state needed:** controller PCI location and BARs, port/route path,
device address, bulk-in/out endpoints, max packet sizes, LUN, capacity. The
module must re-address the device through its own hub/port state; the boot core
must stop the BOT state machine first.

> USB boot requires reordering: `usb::init()` at `src/main.rs:182` must run
> before the mount at `:143`, or the mount must be retried after USB comes up.
> This is explicitly out of scope for this change (boot init is not owned here).

---

## 4. Handoff contract (boot core → module)

### 4.1 Preconditions

1. The device record is flagged `boot_core` (`src/kernel/driver_model.rs:36-40`).
   Nothing sets it today; boot-core registration must call `set_boot_core`
   (`src/kernel/driver_model.rs:228-237`).
2. The module is ABI v3, declares the `takeover` metadata flag and matches the
   device (`src/kernel/apdrv.rs:1591-1594`).
3. The module exports `apdrv_handoff(handle)` and its `BlockOpsV1` provides
   `quiesce` and `release` (`src/drivers/block_dev.rs:503-520`).

### 4.2 What the module receives

- The opaque device handle (`u32`), resolved through `dev_get_loc`,
  `dev_get_id`, `dev_get_bar` (`src/kernel/driver_model.rs:239-308`;
  documented in `docs/DRIVER_ABI.md:111-119`).
- Exclusive ownership of the controller after handoff; no kernel structs or
  pointers cross the boundary.
- Geometry already discovered by the boot core (capacity, sector size), for
  cross-checking its own IDENTIFY/Identify output.

### 4.3 Sequence

The kernel-side sequence from `docs/DRIVER_EXPANSION_PLAN.md` §3.3, mapped to
today's code:

1. **Stop new I/O to the device.** Not implemented. The boot reader's
   `retire()` is the read-side primitive; it must be called only after the
   filesystem no longer needs the device.
2. **Drain in-flight I/O (bounded).** The boot reader is synchronous, so once
   the caller stops calling `read` there is nothing in flight.
3. **Call boot-core `quiesce()`.** Not implemented; the boot core path has no
   ops table of its own yet.
4. **Call module `ops_handoff(handle)`.** Kernel call exists
   (`src/kernel/apdrv.rs:1595-1599`).
5. **Atomically repoint the registry entry.** Not implemented; the block
   registry only has module-owned entries and unregister
   (`src/drivers/block_dev.rs:593-645`, `:650-695`).
6. **Call boot-core `release()` and mark it inert.** Not implemented; the
   `BootReader::retire()` + `is_inert()` pair is the state primitive.

A minimal first implementation that respects the ownership constraints is:
module registers its own new block slot (`blk_register`), the boot path keeps
using the old slot until the module's handoff returns success, then the boot
slot is retired and the filesystem is re-mounted from the new slot. That
avoids an in-place repoint while the filesystem holds references.

### 4.4 When the boot path goes inert

The boot read path is inert when all of the following have happened:

- the module's `apdrv_handoff` returned 0;
- `driver_model::takeover_device` committed (`src/kernel/driver_model.rs:155-171`);
- the replacement block device is registered and the filesystem is using it;
- `BootReader::retire()` was called for the old slot.

Until the last step, a failed handoff must leave the boot path serving: the
plan's rule is that a failed handoff degrades performance at worst and never
destabilizes a mounted root (`docs/DRIVER_EXPANSION_PLAN.md` §3.3-§3.4).

### 4.5 Module-side cleanup requirements

- The module must not touch the controller before the boot core has stopped it.
- The module must not reuse boot-core DMA pages; it allocates its own
  (`drivers-modules/virtio-blk/src/lib.rs` does this via the SDK).
- On probe/handoff failure the module must release its DMA and disable bus
  mastering, as the reference module does on its error paths
  (`drivers-modules/virtio-blk/src/lib.rs:534-600`).

---

## 5. Failure modes

| Failure | Current behavior | Boot-core rule |
|---|---|---|
| No bootable controller | `Storage: No AegisFS volume found...` (`src/kernel/storage.rs:185-187`), then `accounts::init` halts (`src/kernel/accounts.rs:30`) | Unchanged: fail closed with an explicit message. |
| Unreadable volume / bad superblock | `AegisFs: mount failed: <reason>` (`src/kernel/storage.rs:146-147`) and continue to the next device | Unchanged; boot reader returns `Io` and poisons itself for that slot. |
| Request over the byte/request cap | n/a today | `RequestTooLarge`; mount fails rather than reading unbounded data. |
| Total budget exhausted | n/a today | `BudgetExhausted`; remaining modules are not loaded. |
| Device disappears | Controller read fails or times out | `Io`; the slot is never re-probed (no hotplug in boot core). |
| Module signature/ABI failure | Logged, boot continues on compiled-in drivers (`docs/DRIVER_ABI.md:267-269`) | Boot core keeps serving root. |
| Handoff failure | Kernel falls through to the next candidate (`src/kernel/apdrv.rs:1605-1628`); no rollback to core is needed yet because no core is flagged | Boot core must stay authoritative; log and continue. |
| Interrupt storm / stray IRQ | Boot core masks interrupts (AHCI `IE=0` `ahci.rs:105`, NVMe `INTMS` `nvme.rs:141`, SDHCI signal mask `sdhci.rs:294-302`) | Boot core never registers an ISR. |
| Boot module writes to the volume | n/a | No write entry point exists in `boot_reader.rs`; volume policy is read-only until `src/main.rs:157`. |

---

## 6. Integration checklist

### Kernel

- [ ] Call `driver_model::set_boot_core(handle, true)` when a boot-core storage
      unit claims a device (`src/kernel/driver_model.rs:228-237`).
- [ ] Open a `BootReader` over the mount candidate and mount read-only through
      it. Today `AegisFsV4::mount` takes `&mut dyn BlockDevice`
      (`src/fs/aegisfs_v4.rs:393-397`); the boot path should take
      `&mut dyn BootRead` (or a read-only mount entry point) in a separately
      reviewed change.
- [ ] Do not re-enter the registry lock: the current mount runs inside
      `block_dev::with_dev` (`src/kernel/storage.rs:113-153`), so use
      `BootReader::open(&mut *dev, caps)` there instead of `open_registry`.
- [ ] Keep the boot reader alive through `kernel::apdrv::init()`
      (`src/main.rs:208`), because module files are read through the same
      mounted volume (`src/kernel/apdrv.rs:465-480`, `src/fs/vfs.rs:701`).
- [ ] Reorder boot init if USB/SD/SCSI should be bootable: today they register
      after the mount (`src/main.rs:144-147`, `:182`).
- [ ] Retire the boot reader only after a successful takeover and filesystem
      re-mount.
- [ ] Add the boot-core allowlist/size-budget CI check
      (`docs/DRIVER_EXPANSION_PLAN.md` §3.5); no such script exists yet.

### Module

- [ ] Export `apdrv_handoff(handle)`.
- [ ] Fill `quiesce`/`release` in `BlockOpsV1`
      (`src/drivers/block_dev.rs:503-520`); the reference module has both `None`
      (`drivers-modules/virtio-blk/src/lib.rs:459-475`).
- [ ] Declare the `takeover` metadata flag in the SDK descriptor.
- [ ] Register the replacement block device before reporting handoff success.

### Tests

- [ ] QEMU matrix per controller: `q35` AHCI, NVMe, IDE, and a `virtio-blk`
      handoff case (`docs/DRIVER_EXPANSION_PLAN.md` §8).
- [ ] Handoff success: boot core serves root, module takes over, reads continue.
- [ ] Handoff failure injection: module handoff returns nonzero; boot core still
      serves root.
- [ ] Cap tests: a request over `max_request_bytes` and one over
      `max_total_bytes` both fail closed.
- [ ] Negative loader tests stay green (`docs/DRIVER_ABI.md:270-315`).

### Docs

- [ ] Update `docs/DRIVER_ABI.md` when the handoff export and replaceable block
      entries become real.
- [ ] Record each driver's verification tier; nothing in this document is above
      T0 (unverified) on hardware.

---

## 7. Verification status of this change

- **Compiles:** `RUSTC_BOOTSTRAP=1 CARGO_TARGET_DIR=/tmp/opencode/target-bootcore cargo check --target x86_64-unknown-none`
  passes with `src/drivers/storage/boot_reader.rs` included from
  `src/drivers/storage/mod.rs`.
- **Unit tests:** included under `#[cfg(test)]` in `boot_reader.rs`; not run by
  the target check.
- **Design-only:** every handoff, mount integration and boot-order item above.
- **No hardware verification** was performed, and none is claimed.
