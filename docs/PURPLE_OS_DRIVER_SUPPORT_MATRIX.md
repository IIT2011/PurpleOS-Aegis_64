# Purple OS Driver Support Matrix

Current as of December 16, 2026. Hardware support and test coverage are listed separately where they differ. Driver *loading* is dynamic (APDRVB bundles + standalone `.apdrv`, data-driven discovery, specificity-ordered probing — `docs/DRIVER_ABI.md`); "compiled-in" below means the fallback/core implementation in `src/drivers/`.

| Area | Current support | Source or verification |
| --- | --- | --- |
| x86-64 kernel, paging and SMP | Disk-backed UEFI boot, four-level paging, ACPI MADT discovery. QEMU CPU enumeration verified with three and five vCPUs | `src/main.rs`, `src/mm/`, `src/kernel/smp.rs` |
| PCI inventory | Boot, `lspci`, and PurpleDetect share a device-name lookup. Unknown models use PCI class labels where available | `src/drivers/pci.rs` |
| Desktop and Bochs VGA | Software compositing on a linear framebuffer. Live mode changes and compositor restart tested in QEMU | `src/compositor/`, `src/drivers/gpu.rs`, `src/drivers/video.rs` |
| Intel Iris Xe Alder Lake-P (`8086:46a6`) | Physical VFIO tests passed for PCI discovery, render forcewake, and reversible GGTT entry access. Aperture-read test awaits hardware verification. Render queue and hardware 3D are pending | `src/drivers/intel_gpu.rs` |
| AMD Radeon | Detection and PM4 staging exist. Generation-specific queue initialization and hardware rendering remain pending | `src/drivers/gpu_accel.rs` |
| NVIDIA | Experimental FIFO code. Hardware rendering is unverified | `src/drivers/gpu_accel.rs` |
| GPU driver packages | Retired `gpu.apdrv` concatenation replaced by signed `GPU.apdrvb` category bundle (Intel `igd` + AMD `amdrdn` members, dual-signed). Loader rejects the legacy magic with a diagnostic | [APDRVB format](APDRVB_FORMAT_SPECIFICATION.md), [DRIVER_ABI](DRIVER_ABI.md) |
| Keyboard and mouse | PS/2 input and USB HID keyboard enumeration in QEMU | `src/drivers/keyboard.rs`, `src/drivers/mouse.rs`, `src/drivers/usb.rs` |
| Network | **Genuine APDRV modules** for Intel e1000 (`drivers-modules/e1000/`, compiled-in e1000 deleted) and RTL8139 (`drivers-modules/rtl8139/`, compiled-in fallback retained), preferred via `apdrv::net_ops()` when bound; native IPv4/TCP-stream/TLS stack in `src/net/`. ABI v3 `virtio-net` module probes modern virtio-pci, reads its MAC and takes an MSI-X vector in QEMU (`scripts/test_qemu_virtio_drivers.py`); its RX/TX data path is not yet verified. Creator-signed QEMU MAC/TX/RX proof for e1000/RTL8139 still pending | `drivers-modules/`, `src/drivers/rtl8139.rs`, `src/net/`, [networking](NETWORKING_AND_TLS.md) |
| Audio | Intel HDA path and PC-speaker fallback | `src/drivers/audio.rs` |
| Storage | ATA PIO, AHCI and first-active NVMe namespace paths. ABI v3 `virtio-blk` module registers `vblk0` through `blk_register` and passes a QEMU capacity + sector-0 read test (`scripts/test_qemu_virtio_drivers.py`); writes are unverified. USB mass storage and SD block I/O remain unavailable | `src/drivers/storage/`, `drivers-modules/virtio-blk/` |
| Filesystems | PurpleFS (unified v2/v3/v4 driver; current format v4) is the system filesystem | `src/fs/`, [PurpleFS contract](PURPLEFS_V3_CONTRACT.md), [v2 design](PURPLEFS_DESIGN.md) |
| Driver authentication | AegisDetect verifies APDRV + APDRVB bundle/member RSA-2048 signatures (fail-closed, ABI/caps checked). The module loader applies W^X to mapped sections. ABI v3 adds a validated metadata/match-table descriptor, capability-gated imports, device handles and signed firmware loading. Other category bundles (CPU/RAM/Storage/Input/Audio/USB/Filesystems) are loader fixtures — real work is compiled-in | `src/security/aegis_detect.rs`, `src/kernel/apdrv.rs`, `drivers-modules/sdk/`, [DRIVER_ABI](DRIVER_ABI.md) |
| Driver SDK and ABI v3 modules | `drivers-modules/sdk` (metadata macro, MMIO, DMA, IRQ, block ops, PCI helpers), `virtio-blk` and `virtio-net` drivers. QEMU runtime test: `scripts/test_qemu_virtio_drivers.py` (10/10 checks) | `drivers-modules/`, `docs/DRIVER_EXPANSION_PLAN.md` |

See [Testing](../TESTING.md) for commands and [Status](../STATUS.md) for the verification record.
