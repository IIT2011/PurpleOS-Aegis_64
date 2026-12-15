# Purple OS / Aegis64 — ARM64 (AArch64) Porting Architecture

> **2026-12-16:** groundwork only — the shipping kernel remains
> x86_64 (`x86_64-unknown-none`); no AArch64 boot path is implemented.
> Target spec `os = "aegis64"` note below is current.

**Status:** Architectural groundwork (`src/arch/aarch64/mod.rs`, `aarch64-aegis64.json`). The target spec now declares `"os": "aegis64"` (previously `"none"`), matching `x86_64-aegis64.json` so `target_os = "aegis64"` cfg gates can be shared.
**Boot Status:** **Not yet bootable / not yet QEMU-verified.** Only `x86_64` is boot-tested.

## Architecture Separation
- `src/arch/x86_64/` — x86-64 GDT, IDT, APIC, SMP trampoline, `SYSCALL`/`SYSRET`, paging.
- `src/arch/aarch64/` — ARMv8-A Stage-1 4 KiB descriptor constants (`DESC_*`, `PXN`/`UXN`), PSCI power-management IDs (`PSCI_SYSTEM_OFF`, `PSCI_SYSTEM_RESET`, `PSCI_CPU_ON_64`), GICv2/v3 MMIO offsets, and `cntvct_el0`/`cntfrq_el0` generic timer helpers.

## Remaining Prerequisites for ARM64 Boot
1. AArch64 assembly entry (`EL2 -> EL1` drop, `TTBR0_EL1`/`TTBR1_EL1` early identity map, `VBAR_EL1` vector table).
2. Device Tree (`DTB`) / UEFI ACPI MADT GICv2/v3 probe and PL011 UART serial driver.
3. `qemu-system-aarch64 -machine virt` EFI boot integration and validation.
