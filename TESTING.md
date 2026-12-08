# Purple OS / Aegis64: Verification and Test Guide

## Current graphics and app checks

- `cargo build --locked --offline` and `cargo check --locked --offline --features signed-components` verify the kernel configurations.
- From `Apps Sources/VLC`, run `cargo test --workspace --locked --offline --target x86_64-unknown-linux-gnu`. Run `bash 'Apps Sources/VLC/build.sh'` from the repository root to produce a native ELF.
- In QEMU with a system disk attached in snapshot mode, run `launch terminal`, `launch purple.files`, and `launch purple.settings` in the serial shell. Then run `window list` to confirm all three windows opened. The installed signed VLC package can also be tested separately with `launch vlc`.
- For Intel VFIO, use the host QEMU configuration that assigns the Iris Xe alongside Bochs VGA. The tested host PCI address was `00:02.0`. Run `gpu3d` in the guest and inspect the host serial output for `IGD ADL-P:` lines. Forcewake and GGTT entry readback are confirmed on `8086:46a6`. An aperture readback does not yet prove command execution. Command completion and pixel output have their own acceptance tests.

> [!WARNING]
> **Active Development Warning:**
> Purple OS and the Aegis64 kernel are under heavy active development.

---

## 1. Test & Build Commands

| Verification Target | Command | Expected Outcome |
| :--- | :--- | :--- |
| **Cargo Check** | `cargo check --target x86_64-unknown-none` | Exit code 0, 0 compilation errors. |
| **Kernel Build** | `cargo build --target x86_64-unknown-none` | Produces `target/x86_64-unknown-none/debug/aegis64`. |
| **Multiboot ELF Bootstrap** | `rust-objcopy -O elf32-i386 target/x86_64-unknown-none/debug/aegis64 target/kernel.elf` | Generates 32-bit ELF wrapper with magic `0x1BADB002`. |
| **APDRV Package Build** | `python scripts/build_apdrv.py` | Generates 17 verified `.apdrv` modules with machine code & PCI tables. |
| **QEMU Multi-Core Boot** | `qemu-system-x86_64 -kernel target/kernel.elf -serial stdio -m 256M -smp 4` | Boots 4 SMP cores, initializes drivers, passes AegisDetect (12/12), reaches shell. |

---

## 2. Kernel Self-Tests via AegisShell 2.0

Once booted into AegisShell, the following automated kernel commands verify hardware subsystems:

* `smptest`: Verifies atomic synchronization and concurrency across all 4 CPU cores simultaneously.
* `gpu3d`: Verifies 3D hardware command submission pipeline for Intel RCS, AMD PM4, or NVIDIA Nouveau pushbuffers.
* `aegisdetect`: Verifies SHA-256 cryptographic hashes for 12 system components under $W \oplus X$ memory protection.
* `lsmod`: Confirms loaded APDRV v3 kernel modules with memory region access permissions.
* `devices`: Inspects peripheral discovery via PurpleDetect.
* `lspci`: Enumerate PCI devices and verify BAR configuration.
