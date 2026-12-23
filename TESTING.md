# Purple OS / Aegis64: Verification and Test Guide

## Current graphics and app checks

- `cargo build --locked --offline` and `cargo check --locked --offline --features signed-components` verify the kernel configurations.
- AegisFS regression evidence: the in-kernel `native test` suite (AegisFS journal fault-injection is test 21/22, cases #1–#40 in `src/fs/aegisfs_v4.rs`) passes on both v3 and v4 boot images; the only tolerated failure is the pre-existing network telemetry test (6/10). See `docs/AEGISFS_V3_CONTRACT.md`.
- Driver regression evidence: boot log must show APDRV bundles/members loaded with 0 failed on a Creator-signed image (data-driven discovery in `/System/Drivers/`); missing/corrupt modules fail closed with reasons and boot continues on compiled-in fallbacks. Genuine e1000/RTL8139 module binding + MAC/TX/RX proof on a signed QEMU image is still pending — see `docs/DRIVER_ABI.md`. The ABI v3 foundation and `virtio-blk`/`virtio-net` modules are exercised by `python3 scripts/test_qemu_virtio_drivers.py --disk build/aegis64-uefi.img`.
- Aegis3D host evidence: `cargo test` in `drivers-modules/aegis3d/` (160 unit + 3 adversarial integration tests per the journal). In the guest, `gpu3d diag` reports the backend; the boot self-test prints `software self-test PASS pixel=0xffff0000` when the software path works. No hardware 3D claim follows from these.
- Command database evidence: `python3 scripts/generate_cmd_dtbase.py --validate` checks the generated payload and its policy attributes against the kernel limits without needing the Creator key. A signed `build/cmd.dtbase` must be regenerated together with kernel changes that consume new attributes; the kernel rejects an unsigned or stale database.
- aarch64 build evidence: `RUSTC_BOOTSTRAP=1 cargo build --target aarch64-aegis64.json -Zjson-target-spec -Z build-std=core,alloc,compiler_builtins`; in QEMU `virt` (`qemu-system-aarch64 -M virt -cpu max -m 256M -display none -serial stdio -device loader,file=<dtb>,addr=0x44000000,force-raw=on -kernel target/aarch64-aegis64/debug/aegis64`) the PL011 banner and parsed DTB memory/UART lines appear. The aarch64 kernel currently halts after the console; no shell.
- Glassy host tests: `cd tools/glassy-host-tests && cargo test --target aarch64-unknown-linux-gnu` (12 tests: fixed-step clock, spring integration, math/easing).
- Creator key rotation evidence: `python3 scripts/resign_creator_artifacts.py --verify-only` re-checks every staged Creator-signed artifact (APDRV modules and APDRVB members/bundles, Voidgate modules/manifest/profiles, application trust policy) against the current public key; run it without `--verify-only` after a rotation to replace signatures in place without touching payload bytes. Kernel/loader metadata is re-signed by `scripts/build_aegis_efi.py --signing-key`.
- rust-glass kernel UI evidence: in `third_party/rust-glass/`, `cargo test -p rust-glass --lib`, `cargo test -p purple-glass`, and the kernel checks `RUSTC_BOOTSTRAP=1 cargo check -p rust-glass --no-default-features --features kernel --target x86_64-unknown-none -Z build-std=core,alloc` and the same for `-p purple-glass`. The ports' verification table is in `PURPLE_PORT.md`.
- Userspace networking evidence: `cargo test` in `sdk/aegis-sdk/libraries/purple-net/` (84 tests per `STATUS.md`), including real TLS 1.3/1.2 handshakes against OpenSSL and QUIC/HTTP-3 interop when the host test environment is available. In the guest, `sock6` runs the dual-stack self-test and `netget <https-url>` exercises the `netd` daemon.
- Voidgate engine evidence: `cargo test` in `services-modules/voidgate/` (39 workspace unit tests per the journal), then the signed-boot service checks (`ring0:voidgate` shell binding, policy persistence) described in `docs/VOIDGATE_FIREWALL_DESIGN.md`.
- ZYRIX/TLS gaps: there is no dedicated guest suite for ZYRIX dispatch or the TLS 1.3 client yet; verify via in-guest `zyrix` shell verbs (read-only bridge) and do not claim network module service until the signed NIC run above exists.
- VLC source lives in the applications repository: from the sibling checkout's `applications/vlc/`, run `cargo test --workspace --locked --offline --target x86_64-unknown-linux-gnu`. Run its `build.sh` (with `PURPLE_OS_ROOT` pointing at this repo) to produce a native ELF/bundle. See `docs/APP_REPOSITORY_SEPARATION.md`.
- In QEMU with a system disk attached in snapshot mode, run `launch terminal`, `launch purple.files`, and `launch purple.settings` in the serial shell. Then run `window list` to confirm all three windows opened. The installed signed VLC package can also be tested separately with `launch vlc`.
- For Intel VFIO, use the host QEMU configuration that assigns the Iris Xe alongside Bochs VGA. The tested host PCI address was `00:02.0`. Run `gpu3d` in the guest and inspect the host serial output for `IGD ADL-P:` lines. Forcewake and GGTT entry readback are confirmed on `8086:46a6`. An aperture readback does not yet prove command execution. Command completion and pixel output have their own acceptance tests.
- If `gpu3d` reports software rendering or no hardware queue, the desktop and
  Settings app still render blur, shadows, and translucency through the CPU
  compositor. Hardware 3D status is reported separately from those effects.

> [!WARNING]
> **Active Development Warning:**
> Purple OS and the Aegis64 kernel are under heavy active development.

---

## 1. Test & Build Commands

Guest tests use a packaged UEFI disk. CI creates an ephemeral Creator key,
builds and signs a disposable development image, packages the UEFI loader,
then boots the disk in QEMU before running the POSIX guest checks.

| Verification Target | Command | Expected Outcome |
| :--- | :--- | :--- |
| **Cargo Check** | `cargo check --target x86_64-unknown-none` | Exit code 0, 0 compilation errors. |
| **Kernel Build** | `cargo build --target x86_64-unknown-none` | Produces `target/x86_64-unknown-none/debug/aegis64`. |
| **Native UEFI Loader** | `rustc --edition=2021 --target x86_64-unknown-uefi -C panic=abort -o target/Aegisx64.efi boot/uefi/main.rs` | Produces the loader, separately from the kernel. |
| **UEFI POSIX guest checks** | `python3 scripts/test_qemu_posix.py --disk build/ci-uefi.img` | Boots the packaged disk through OVMF and checks the POSIX shell output. Requires QEMU and OVMF. |
| **APDRV Package Build** | `python scripts/build_apdrv.py` | Generates unsigned fixtures. Supply `--signing-key` to produce packages the kernel can authenticate. |
| **QEMU Multi-Core Boot** | `make run-headless` with `UEFI_CODE`, `UEFI_VARS`, and a disk from the [boot trust guide](docs/AEGISDETECT_BOOT_TRUST.md) | AegisX64 verifies the kernel on AegisFS, then the guest starts its CPUs and reaches the shell. |

---

## 2. Kernel Self-Tests via AegisShell 2.0

Once booted into AegisShell, the following automated kernel commands verify hardware subsystems:

* `smptest`: Verifies atomic synchronization and concurrency across all 4 CPU cores simultaneously.
* `gpu3d` / `gpu3d diag`: Reports the current graphics acceleration and queue status; `diag` exposes Aegis3D diagnostics.
* `aegisdetect`: Reports the disk integrity checks for the configured component list.
* `lsmod`: Confirms loaded APDRV v3 kernel modules with memory region access permissions.
* `devices`: Inspects peripheral discovery via PurpleDetect.
* `lspci`: Lists PCI function addresses, device names where known, and raw IDs.
* `ipv6config` / `ping6` / `sock6`: Configures IPv6, sends ICMPv6 echo, and runs the dual-stack socket self-test.
* `netget <https-url>`: Exercises the Ring-3 `netd` daemon (launch it first with `launch netd`).
* `ring0:voidgate`: Inspects or controls the signed Voidgate service from the serial console.

## 3. Boot and device regression checks

- Boot a signed development image with 3 or 5 vCPUs. Check the discovered and
  online CPU counts, the PCI inventory, the AegisFS mount, and the shell prompt.
- Boot isolated copies of the development image with the kernel file missing or
  with an invalid kernel signature. Expect a loader error before the kernel starts.
- For the command database check, use a development image with a valid kernel
  signature and omit `/System/CLI/cmd.dtbase` from the system volume. Expect
  AegisFS to mount and AegisDetect to halt before the shell.
- Copy a file larger than 4 KiB to `/tmp`. Expect a size error and verify any
  existing destination is intact. A file exactly 4 KiB should copy successfully.

To verify APDRV source logging and hardware matching with the development image:

```sh
python scripts/test_qemu_hardware_driver_matching.py \
  --firmware-code /path/to/OVMF_CODE.fd \
  --firmware-vars /path/to/OVMF_VARS.fd \
  --disk build/aegis64-uefi.img
```

The test boots once with standard hardware and once with Intel HDA and xHCI
attached. It checks APDRV package results and the running modules from `lsmod`.

For the Virtio block/network modules:

```sh
python3 scripts/test_qemu_virtio_drivers.py --disk build/aegis64-uefi.img
```

It boots the signed image with the Virtio devices attached and checks the
driver modules bind and complete their block/network operations.
