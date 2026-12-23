# IDE/PATA driver module — port report

Crate: `drivers-modules/ide/` (`aegis64-driver-ide`)
Target: `x86_64-unknown-none`, APDRV ABI v3, unsigned build (no signing key used)
Status of verification: **compile/package only** (no QEMU, no hardware).

## 1. Summary

This module ports the kernel's legacy ATA PIO block driver and the ATAPI
CD-ROM path that shares the same IDE channels:

- `src/drivers/storage/ata_pio.rs` → `drivers-modules/ide/src/ata_pio.rs`
- `src/drivers/storage/atapi.rs` → `drivers-modules/ide/src/atapi.rs`
- `src/arch/x86_64/io.rs` + `src/drivers/pit.rs` delays → `drivers-modules/ide/src/pio.rs`
- `BlockDevice`/registry glue → `BlockOpsV1` tables + `blk_register` in `drivers-modules/ide/src/lib.rs`

ATAPI is included because it is the same controller path: it probes the same
four legacy channel/drive combinations, uses the same command block and the
same polling model as ATA PIO, and the kernel's ATAPI driver imports the
`ata_pio` channel constants. It is exposed as read-only CD block devices.

## 2. Ported functions

### ATA PIO (`ata_pio.rs`)

| Kernel item | Module item | Notes |
|---|---|---|
| `ATA_PRIMARY_IO/CTRL`, `ATA_SECONDARY_IO/CTRL`, `ATA_LBA28_SECTOR_LIMIT` | same constants | unchanged |
| `AtaDevice` + `AtaDevice::new` | same | `new` is no longer `const` (uses `copy_nonoverlapping` for the name) |
| `wait_not_busy` | same | delays via local PIT channel-2 helper |
| `wait_drq` | same | unchanged logic |
| `identify` | same | IDENTIFY DEVICE, model words 27..46, LBA48 capacity capped at 2^28 sectors |
| `BlockDevice::read_blocks` | `AtaDevice::read_blocks` | LBA28 READ SECTORS, bounds-checked |
| `BlockDevice::write_blocks` | `AtaDevice::write_blocks` | LBA28 WRITE SECTORS, bounds-checked |
| `BlockDevice::flush` | `AtaDevice::flush` | CACHE FLUSH (0xE7), same timeout and diagnostics |
| `BlockDevice::flush_is_durable` | implied by `BlockOpsV1.flush = Some(..)` | kernel `ModuleBlock` reports durable iff flush is present |
| `name/block_size/total_blocks/category` | `BlockOpsV1` name/`ata_block_size`/`ata_total_blocks`/`category = 1` (Hdd) | one vtable per `ata0..ata3` |

### ATAPI (`atapi.rs`)

| Kernel item | Module item | Notes |
|---|---|---|
| register/status/IR constants, SCSI opcodes | same | unchanged |
| `AtapiChannel::{describe,irq}` | same | |
| `delay_400ns`, `select_device` | same | |
| `wait_bsy_clear`, `wait_drq`, `wait_probe_result` | same | delays via local PIT helper |
| `transfer_in` | same | length-checked, unchecked buffer writes after checks |
| `packet_in` | same | PACKET command, CDB, per-DRQ byte count |
| `request_sense`, `exec_in`, `exec_none` | same | UNIT ATTENTION retry preserved |
| `identify_packet` | same | signature 14h/EBh, IDENTIFY PACKET DEVICE |
| `inquiry`, `read_capacity`, `test_unit_ready`, `start_stop`, `read_one_block` | same | |
| `trim_ascii` | same, but returns `&[u8]` | no `str` conversion (see §6) |
| `probe` | same | CD-ROM type 5 only |
| `AtapiBlock::read_blocks` | `read_blocks` | 2048-byte blocks, capacity re-checked |
| `AtapiBlock::write_blocks` | `BlockOpsV1.write = None` | kernel returns I/O error for absent write |
| `AtapiBlock::flush/flush_is_durable` | `flush = None` | kernel reports non-durable |
| `eject`, `load_tray` | same, exported as `atapi_eject` / `atapi_load_tray` | no kernel caller exists yet |

### Deliberately not ported

- `purple_detect::register` device discovery records: no APDRV equivalent;
  replaced by `log_str` diagnostics.
- `Spinlock<AtapiState>`: module state is a boot-time static table; the kernel
  block registry serializes all `BlockOpsV1` calls today (see §7).
- `BlockDevice` trait impls and the kernel block registry/cache: replaced by
  `BlockOpsV1` registration.
- Partition scan, GPT, AegisFS mount: stay in the kernel.

## 3. PCI binding model

The match table uses one entry: PCI `class 0x01`, `subclass 0x01` (IDE
interface), with `MATCH_CLASS | MATCH_SUBCLASS`. No vendor/device IDs are
invented; the APDRV header is built with `--vendor 0x0000 --device 0x0000`
because ABI v3 matching uses the metadata match table.

`driver_probe(handle)`:

1. Verifies the handle is a PCI IDE device (`dev_get_id`).
2. Resolves channel bases from I/O BARs 0/1 (primary) and 2/3 (secondary)
   via `dev_get_bar`; compatibility-only channels fall back to the legacy
   ports `0x1F0/0x3F6` and `0x170/0x376`. A channel in native mode without a
   BAR is left for another PCI function of the same controller.
3. Probes master/slave on each not-yet-probed channel with IDENTIFY; ATA
   drives become read/write block devices, ATAPI signature devices go
   through the packet path and become read-only CD block devices.
4. Returns `PROBE_OK` when it probed at least one channel, `PROBE_NOMATCH`
   otherwise.

Only PCI-attached IDE controllers can bind; a pure ISA IDE channel has no
device handle and remains served by the boot core.

## 4. Kernel services needed

All imports are from the documented APDRV ksym contract; capabilities
declared: `CAP_PCI | CAP_BLOCK` (header caps `0x82`, metadata caps `0x82`).

| Import | Capability | Use |
|---|---|---|
| `dev_get_loc`, `dev_get_id`, `dev_get_bar` | `PCI` | identify/bind the controller, resolve I/O BARs |
| `port_read_u8/u16`, `port_write_u8/u16` | `PCI` | ATA/ATAPI register and data access, PIT delay |
| `log_str` | — | diagnostics |
| `blk_register`, `blk_unregister` | `BLOCK` | expose `ata0..ata3` / `cd0..cd3`, unregister in `fini` |
| `memcpy`/`memset` | — | compiler-rt surface (name copy, buffers) |

No IRQ, DMA, MMIO or firmware imports are used: the driver is polled PIO,
like the kernel original.

## 5. What must remain in the kernel boot core

The kernel must keep a polled, single-device, read-only ATA PIO path (and the
AHCI/NVMe/USB equivalents) to reach and mount the root volume before
`/System/Drivers` is readable. The module cannot bootstrap itself: it is loaded
from the system volume, so the mount path that reads that volume has to exist
before any module runs. Concretely, boot core keeps:

- channel/drive selection, IDENTIFY, and `read_blocks` for the root device;
- the PIT-based bounded waits (or a deadline source) used by that path;
- serial console, PCI enumeration, PMM/VMM, block registry, AegisFS/GPT.

Writes, cache flush, ATAPI, and multi-drive enumeration can live in the module
once handoff exists.

## 6. Gaps and handoff needs

1. **Boot-core takeover is not wired for storage.** `driver_model::set_boot_core`
   is never called by the ATA boot path, so the IDE controller has no
   `boot_core` flag. This module therefore returns `PROBE_OK` and registers a
   second set of block devices (`ata0..ata3`) while the compiled-in ones are
   still registered. Needed kernel work: flag boot devices, give boot core a
   `BlockOpsV1`, implement `quiesce`/handoff, and let the module return
   `APDRV_PROBE_TAKEOVER` (2).
2. **No timer/delay import.** `pit_get_ticks` exists in ksym but is not in the
   packager's driver import allowlist, so the module reproduces
   `pit::delay_us` by programming PIT channel 2 through port I/O. That matches
   the kernel helper but briefly owns channel 2; a `delay_us`/`pit_get_ticks`
   import would be safer. If the kernel ever probes drivers concurrently with
   PC-speaker use, the delays can be disturbed.
3. **No IRQ support.** The original is polled PIO; IRQ 14/15 are not requested.
   Any future DMA/IRQ mode needs `CAP_IRQ` and the IRQ imports.
4. **ATAPI media events.** No hotplug/media-change notification and no ioctl
   entry (`entry_ioctl` is absent from the package). `atapi_eject` /
   `atapi_load_tray` are exported, but the kernel has no lookup for them yet,
   and capacity is cached (no re-scan after a disc change).
5. **Runtime unload is not safe** per the ABI; `driver_fini` unregisters slots,
   but the kernel refuses unload while devices are bound, and outstanding
   callers are not quiesced.
6. **Split PCI functions.** Channel de-duplication is per channel; if a
   controller exposes a channel in native mode without a BAR on the probed
   function, that channel is deferred to the owning function. Controllers that
   hide ports in vendor-specific registers are not handled.
7. **No ISA-only controllers.** Without a PCI device handle the module never
   runs; those channels stay boot core.
8. **LBA28 only**, matching the kernel driver (capacity capped at 2^28
   sectors). LBA48 addressing and UDMA/DMA modes are not ported because the
   kernel driver does not implement them either.
9. **Read-only root assumptions.** `write_blocks`/`flush` are exported through
   the vtable, but a handoff while the root is mounted read-only must keep the
   kernel's read-only policy wrapper (`ReadOnlyBlockDevice`) in place.
10. **Core-library restrictions.** Modules cannot import non-inlined `core`
    symbols, so this port avoids `str::from_utf8`, checked indexing and
    `copy_from_slice` panic paths; runtime strings are logged as bytes and
    buffer accesses use explicit bounds checks plus unchecked accesses.

## 7. Concurrency assumptions

The kernel block registry calls `BlockOpsV1` callbacks while holding its
registry lock (`block_dev::with_dev`), and `blk_register`/`blk_unregister`
also run under that lock. The module's static drive table is written only
during the single-threaded boot probe and read through the `ctx` pointer
afterwards, so no module-local lock is needed. This must be revisited if the
kernel ever releases the registry lock around driver callbacks.

## 8. Verification performed

Command (no signing key, output outside the repo):

```bash
python3 scripts/build_driver_apdrv.py \
  --crate-dir drivers-modules/ide --name ide \
  --desc "Legacy IDE/PATA (ATA PIO + ATAPI) driver (module)" \
  --vendor 0x0000 --device 0x0000 --abi-major 3 --caps 0x82 \
  --exports "atapi_eject,atapi_load_tray" \
  --out /tmp/opencode/ide.apdrv --target-dir /tmp/opencode/target-ide
```

Result:

```
[OK] /tmp/opencode/ide.apdrv (38381 bytes) text=27129 rodata=1376 data=656 bss=2
imports=['dev_get_bar', 'port_write_u8', 'port_read_u8', 'port_read_u16', 'log_str',
         'blk_register', 'port_write_u16', 'blk_unregister', 'dev_get_id', 'dev_get_loc',
         'memset', 'memcpy']
relocs=421 exports=['atapi_eject', 'atapi_load_tray']
```

Additional read-only inspection of the package confirmed:

- header `APDRV100`, version 3, type `AEGISMOD`, ABI major 3, caps `0x0082`;
- CRC-32 matches the stored checksum;
- ABI v3 metadata `APM3`, version 3, size 64, `caps_hi = 0`, match count 1;
- match entry: bus PCI, flags `0x18` (class+subclass), class `0x01`,
  subclass `0x01`;
- all 12 imports are in the driver ABI allowlist;
- entries: `driver_init`, `driver_probe`, `driver_fini` present; `ioctl`
  absent as expected.

No QEMU boot, no hardware test, and no signature verification was possible
here (image signing was explicitly out of scope). A QEMU run on `q35` with a
PIIX IDE disk (`-drive if=ide`) would be the next step: stage the signed
`ide.apdrv` in the Storage bundle, boot, and expect the module to load, match
the IDE controller, log `IDE: ATA registered, sectors=...`, and show
`BlockDev: Registered 'ata0'`; sector-0 read and write/flush tests would
follow.
