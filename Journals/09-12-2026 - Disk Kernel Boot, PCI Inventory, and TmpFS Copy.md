# December 9, 2026 — disk-backed kernel boot and device verification

AegisX64 now opens the PurpleFS partition on its own GPT disk and reads
`/System/Kernel/kernel.elf` and `/System/Kernel/kernel.sig`. It checks the
Creator signature before loading the ELF. The EFI System Partition carries the
loader. The kernel requires the disk-backed UEFI handoff. The system disk builder
can include the two kernel files when it generates the signed component manifest.

QEMU verified that a missing kernel and an invalid signature stop the loader.
Direct Multiboot reached the kernel's entry guard and stopped before normal boot.
A development UEFI image with a properly signed disk kernel reached AegisShell
with three vCPUs online. Firmware Secure Boot with enrolled release certificates
was outside this verification.

A separate command database regression test mounted PurpleFS, passed the three
configured component hashes, then halted before AegisShell because
`/System/CLI/cmd.dtbase` was absent. Serial input after that halt produced no command
output.

PCI enumeration identified 440FX and Q35 chipsets, Intel 82540EM and Realtek
RTL8139 Ethernet, Intel HDA, and QEMU xHCI in different QEMU configurations. The
boot inventory and `lspci` now share a device-name table and show full PCI function
addresses. An unlisted QEMU test device remained visible with a generic label and
its raw IDs. QEMU brought all discovered vCPUs online in both three- and five-vCPU
runs.

The APDRV log names the module and source package, and reports hardware skips and
load failures separately. The driver matching test waits for the shell prompt
before requesting `lsmod`.

A 411,640-byte font previously copied to `/tmp` as a 4,096-byte file while the shell
reported success. Both terminal paths now reject oversized copies before writing.
Serial QEMU tests confirmed a successful exact-limit copy and verified that an
oversized copy preserves an existing file and leaves an absent destination absent.

- [Current status](../STATUS.md)
- [Boot and signing workflow](../docs/AEGISDETECT_BOOT_TRUST.md)
- [Verification guide](../TESTING.md)
