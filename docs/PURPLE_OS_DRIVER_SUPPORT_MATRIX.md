# Purple OS Driver Support Matrix

Current as of December 9, 2026. Hardware support and test coverage are listed separately where they differ.

| Area | Current support | Source or verification |
| --- | --- | --- |
| x86-64 kernel, paging and SMP | Disk-backed UEFI boot, four-level paging, ACPI MADT discovery. QEMU CPU enumeration verified with three and five vCPUs | `src/main.rs`, `src/mm/`, `src/kernel/smp.rs` |
| PCI inventory | Boot, `lspci`, and PurpleDetect share a device-name lookup. Unknown models use PCI class labels where available | `src/drivers/pci.rs` |
| Desktop and Bochs VGA | Software compositing on a linear framebuffer. Live mode changes and compositor restart tested in QEMU | `src/compositor/`, `src/drivers/gpu.rs`, `src/drivers/video.rs` |
| Intel Iris Xe Alder Lake-P (`8086:46a6`) | Physical VFIO tests passed for PCI discovery, render forcewake, and reversible GGTT entry access. Aperture-read test awaits hardware verification. Render queue and hardware 3D are pending | `src/drivers/intel_gpu.rs` |
| AMD Radeon | Detection and PM4 staging exist. Generation-specific queue initialization and hardware rendering remain pending | `src/drivers/gpu_accel.rs` |
| NVIDIA | Experimental FIFO code. Hardware rendering is unverified | `src/drivers/gpu_accel.rs` |
| GPU driver packages | `gpu.apdrv` can hold signed `igd.apdrv` and `amdrdn.apdrv` members. The loader matches and authenticates member images and logs the source package for each loaded member | [APDRV format](APDRV_FORMAT_SPECIFICATION.md) |
| Keyboard and mouse | PS/2 input and USB HID keyboard enumeration in QEMU | `src/drivers/keyboard.rs`, `src/drivers/mouse.rs`, `src/drivers/usb.rs` |
| Network | E1000 and RTL8139 drivers with a native IPv4 stack | `src/drivers/e1000.rs`, `src/drivers/rtl8139.rs`, `src/net/` |
| Audio | Intel HDA path and PC-speaker fallback | `src/drivers/audio.rs` |
| Storage | ATA PIO, AHCI and first-active NVMe namespace paths. USB mass storage and SD block I/O remain unavailable | `src/drivers/storage/` |
| Filesystems | PurpleFS (unified v2/v3/v4 driver; current format v4) is the system filesystem | `src/fs/`, [PurpleFS contract](PURPLEFS_V3_CONTRACT.md), [v2 design](PURPLEFS_DESIGN.md) |
| Driver authentication | AegisDetect verifies APDRV signatures. The module loader applies W^X to mapped sections | `src/security/aegis_detect.rs`, `src/kernel/apdrv.rs` |

See [Testing](../TESTING.md) for commands and [Status](../STATUS.md) for the verification record.
