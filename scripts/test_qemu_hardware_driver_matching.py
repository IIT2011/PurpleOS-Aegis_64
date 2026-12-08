#!/usr/bin/env python3
"""
Test Suite: PurpleDetect Hardware-Driven APDRV Bundle Matching & Auto-Loading.
Verifies:
  Session 1 (Standard Hardware):
    - PurpleDetect scans hardware at boot.
    - Matches and loads only detected hardware drivers:
        * cpu.apdrv (Core)
        * ram.apdrv (Core)
        * filesystems.apdrv (Core)
        * storage.apdrv (Matched: ATA/IDE)
        * input.apdrv (Matched: PS/2)
        * gpu.apdrv (Matched: Bochs VGA)
        * network.apdrv (Matched: Intel E1000)
    - Skips non-present hardware:
        * audio.apdrv (Skipped)
        * usb.apdrv (Skipped)
    - Confirms lsmod contains active drivers and does NOT contain audio or usb.

  Session 2 (Attached Hardware with Intel HDA Audio & xHCI USB):
    - Launches QEMU with -device intel-hda -device hda-duplex -device qemu-xhci.
    - PurpleDetect discovers Audio and USB controllers on PCI bus.
    - Matches and loads audio.apdrv and usb.apdrv automatically!
    - Confirms lsmod contains both 'audio' and 'usb' in RUNNING state!
"""

import argparse
import shutil
import subprocess
import tempfile
from pathlib import Path
import time

def run_session(config, desc, extra_qemu_args, expected_checks, unexpected_checks):
    print(f"\n=== Running {desc} ===")
    with tempfile.TemporaryDirectory() as tmpdir:
        vars_path = Path(tmpdir) / "vars.fd"
        shutil.copyfile(config.firmware_vars, vars_path)
        qemu_cmd = [
            "qemu-system-x86_64",
            "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={config.firmware_code}",
            "-drive", f"if=pflash,unit=1,format=raw,file={vars_path}",
            "-drive", f"file={config.disk},format=raw,index=0,media=disk",
            "-snapshot",
            "-serial", "stdio",
            "-display", "none",
            "-monitor", "none",
            "-m", "512M",
            "-smp", "4",
            "-no-reboot",
        ] + extra_qemu_args

        log_path = Path(tmpdir) / "serial.log"
        with log_path.open("w") as log:
            proc = subprocess.Popen(
                qemu_cmd,
                stdin=subprocess.PIPE,
                stdout=log,
                stderr=subprocess.STDOUT,
                text=True,
            )
            prompt = "aegis64@purple:~$ "

            def wait_for_prompt(count):
                deadline = time.monotonic() + 120
                while time.monotonic() < deadline:
                    if log_path.read_text(errors="replace").count(prompt) >= count:
                        return True
                    if proc.poll() is not None:
                        break
                    time.sleep(0.05)
                return False

            try:
                all_ok = wait_for_prompt(1)
                if all_ok:
                    proc.stdin.write("lsmod\n")
                    proc.stdin.flush()
                    all_ok = wait_for_prompt(2)
                if not all_ok:
                    print("[FAIL] Timed out waiting for the shell or lsmod to finish")
            finally:
                if proc.poll() is None:
                    proc.terminate()
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
        stdout_data = log_path.read_text(errors="replace")
        print("--- Verifying Required Patterns ---")
        for label, pattern in expected_checks:
            if pattern in stdout_data:
                print(f"[OK] {label}")
            else:
                print(f"[FAIL] {label}: Pattern '{pattern}' not found")
                all_ok = False

        print("--- Verifying Excluded Patterns ---")
        for label, pattern in unexpected_checks:
            if pattern not in stdout_data:
                print(f"[OK] {label} (correctly absent)")
            else:
                print(f"[FAIL] {label}: Unexpected pattern '{pattern}' found in output")
                all_ok = False

        return all_ok, stdout_data

def main():
    parser = argparse.ArgumentParser(description="Check APDRV matching in a development UEFI disk")
    parser.add_argument("--firmware-code", type=Path, required=True)
    parser.add_argument("--firmware-vars", type=Path, required=True)
    parser.add_argument("--disk", type=Path, default=Path("build/aegis64-uefi.img"))
    config = parser.parse_args()
    for path in (config.firmware_code, config.firmware_vars, config.disk):
        if not path.is_file():
            parser.error(f"file not found: {path}")
    print("=================================================================")
    print("  PURPLEDETECT HARDWARE-DRIVEN APDRV DRIVER MATCHING TEST SUITE  ")
    print("=================================================================")

    # Session 1: Standard Hardware (No audio, no USB controller attached)
    s1_expected = [
        ("Core CPU Loaded", "APDRV: loaded module cpu from kernel-embedded:build/drivers_apdrv/cpu.apdrv"),
        ("Core RAM Loaded", "APDRV: loaded module ram from kernel-embedded:build/drivers_apdrv/ram.apdrv"),
        ("Core Filesystems Loaded", "APDRV: loaded module filesystems from kernel-embedded:build/drivers_apdrv/filesystems.apdrv"),
        ("Storage Driver Matched", "APDRV: loaded module storage from kernel-embedded:build/drivers_apdrv/storage.apdrv"),
        ("Input Driver Matched", "APDRV: loaded module input from kernel-embedded:build/drivers_apdrv/input.apdrv"),
        ("GPU Driver Matched", "APDRV: loaded module gpu from kernel-embedded:build/drivers_apdrv/gpu.apdrv"),
        ("Network Driver Matched", "APDRV: loaded module network from kernel-embedded:build/drivers_apdrv/network.apdrv"),
        ("Audio Driver Skipped", "APDRV: skipped kernel-embedded:build/drivers_apdrv/audio.apdrv (no matching AUDIO hardware)"),
        ("USB Driver Skipped", "APDRV: skipped kernel-embedded:build/drivers_apdrv/usb.apdrv (no matching BUS hardware)"),
        ("Driver Load Summary", "APDRV: boot packages: 7 loaded, 2 skipped, 0 failed"),
        ("LSMOD Has Storage", "storage                         RUNNING"),
        ("LSMOD Has Network", "network                         RUNNING"),
        ("LSMOD Has GPU", "gpu                             RUNNING"),
        ("LSMOD Has Filesystems", "filesystems                     RUNNING"),
    ]
    s1_unexpected = [
        ("Audio NOT in LSMOD", "audio                           RUNNING"),
        ("USB NOT in LSMOD", "usb                             RUNNING"),
    ]
    s1_ok, _ = run_session(config, "Session 1: Standard Hardware (Audio/USB Absent)", [], s1_expected, s1_unexpected)

    # Session 2: Attached Audio (Intel HDA) & USB (xHCI) Controller
    s2_extra = [
        "-device", "intel-hda",
        "-device", "hda-duplex",
        "-device", "qemu-xhci"
    ]
    s2_expected = [
        ("Storage Driver Matched", "APDRV: loaded module storage from kernel-embedded:build/drivers_apdrv/storage.apdrv"),
        ("Audio Driver Matched", "APDRV: loaded module audio from kernel-embedded:build/drivers_apdrv/audio.apdrv"),
        ("USB Driver Matched", "APDRV: loaded module usb from kernel-embedded:build/drivers_apdrv/usb.apdrv"),
        ("Driver Load Summary (9 loaded, 0 skipped)", "APDRV: boot packages: 9 loaded, 0 skipped, 0 failed"),
        ("LSMOD Has Audio", "audio                           RUNNING"),
        ("LSMOD Has USB", "usb                             RUNNING"),
    ]
    s2_unexpected = [
        ("No Skipped Audio Message", "APDRV: skipped kernel-embedded:build/drivers_apdrv/audio.apdrv"),
        ("No Skipped USB Message", "APDRV: skipped kernel-embedded:build/drivers_apdrv/usb.apdrv"),
    ]
    s2_ok, _ = run_session(config, "Session 2: Attached Hardware (Intel HDA & xHCI USB Present)", s2_extra, s2_expected, s2_unexpected)

    if s1_ok and s2_ok:
        print("\n>>> ALL PURPLEDETECT HARDWARE MATCHING TESTS PASSED (100%)! <<<")
        return 0
    else:
        print("\n>>> SOME TESTS FAILED! <<<")
        return 1

if __name__ == "__main__":
    raise SystemExit(main())
