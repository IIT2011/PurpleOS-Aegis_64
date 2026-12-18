#!/usr/bin/env python3
"""Test Suite: ABI v3 virtio driver modules (virtio-blk, virtio-net).

Boots the signed UEFI image in QEMU q35 with a modern (disable-legacy=on)
virtio-blk-pci disk and a virtio-net-pci NIC, then asserts from the serial
log that:
  - both ABI v3 modules load through the APDRV loader,
  - the v3 metadata descriptor and match table bind them to the right
    device handles,
  - virtio-blk registers a block device whose capacity matches the
    backing image and whose sector-0 smoke read returns the backing
    image's first four bytes,
  - virtio-net reads the QEMU MAC from device config and allocates an
    MSI-X vector.

Prerequisites: build/ci-uefi.img built from the current sources with
build/drivers_apdrv/virtio-blk.apdrv and virtio-net.apdrv staged (see
scripts/build_driver_apdrv.py and build/mkaegisfs_disk).

Requires QEMU, OVMF firmware under firmware/uefi/, and -cpu max for
SMAP/SMEP. Reports runtime evidence only.
"""

import argparse
import shutil
import struct
import subprocess
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--disk", type=Path, default=ROOT / "build/ci-uefi.img")
    parser.add_argument("--timeout", type=int, default=300)
    parser.add_argument("--log", type=Path, default=ROOT / "build/virtio-driver-qemu.log")
    args = parser.parse_args()

    code = ROOT / "firmware/uefi/OVMF_CODE.4m.fd"
    vars_src = ROOT / "firmware/uefi/OVMF_VARS.4m.fd"
    for p in (args.disk, code, vars_src):
        if not p.exists():
            raise SystemExit(f"error: missing {p}")
    tmp = tempfile.mkdtemp(prefix="purpleos-virtio-")
    vars_copy = Path(tmp) / "OVMF_VARS.fd"
    shutil.copyfile(vars_src, vars_copy)

    # 16 MiB backing disk with a recognizable first sector.
    blk_path = Path(tmp) / "vblk.img"
    blk = bytearray(16 * 1024 * 1024)
    blk[0:8] = b"PURTIOBL"
    struct.pack_into("<I", blk, 8, 0xC0FFEE42)
    for i in range(512, 4096):
        blk[i] = (i * 7) & 0xFF
    blk_path.write_bytes(bytes(blk))
    expected_magic = struct.unpack_from("<I", blk, 0)[0]

    cmd = [
        "qemu-system-x86_64", "-machine", "q35",
        "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,unit=1,format=raw,file={vars_copy}",
        "-drive", f"file={args.disk},format=raw,index=0,media=disk",
        "-drive", f"file={blk_path},format=raw,if=none,id=vblk",
        "-device", "virtio-blk-pci,disable-legacy=on,drive=vblk",
        "-netdev", "user,id=vnet",
        "-device", "virtio-net-pci,disable-legacy=on,netdev=vnet",
        "-snapshot", "-serial", "stdio", "-display", "none",
        "-cpu", "max", "-m", "256M", "-smp", "4", "-no-reboot",
    ]
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, cwd=ROOT)
    buf = []
    lock = threading.Lock()

    def reader():
        try:
            while True:
                ch = proc.stdout.read(1)
                if not ch:
                    break
                with lock:
                    buf.append(ch.decode("utf-8", "replace"))
        except Exception:
            pass

    threading.Thread(target=reader, daemon=True).start()

    def text():
        with lock:
            return "".join(buf)

    deadline = time.time() + args.timeout
    try:
        while time.time() < deadline:
            if "aegis64@purple:~$" in text():
                break
            if proc.poll() is not None:
                break
            time.sleep(0.2)
        # Give the probe logs time to drain after the prompt.
        time.sleep(2)
    finally:
        out = text()
        args.log.parent.mkdir(parents=True, exist_ok=True)
        args.log.write_text(out)
        try:
            proc.kill()
        except Exception:
            pass
        shutil.rmtree(tmp, ignore_errors=True)

    checks = [
        ("shell reached", "aegis64@purple:~$" in out),
        ("virtio-blk v3 module loaded", "loaded module virtio-blk" in out),
        ("virtio-net v3 module loaded", "loaded module virtio-net" in out),
        ("virtio-blk bound", "APDRV: device handle 3 bound" in out),
        ("virtio-net bound", "APDRV: device handle 4 bound" in out),
        ("vblk registered", "BlockDev: Registered 'vblk0'" in out),
        ("vblk capacity 32768", "VBLK: capacity sectors=32768" in out),
        ("vblk sector0 read", f"VBLK: sector0 magic={expected_magic}" in out),
        ("vnet mac 52:54:00:12:34:56",
         "VNET: mac_lo=21586" in out and "VNET: mac_hi=5649426" in out),
        ("vnet irq allocated", "VNET: irq_vector=96" in out),
    ]
    failed = 0
    for label, ok in checks:
        print(f"{'PASS' if ok else 'FAIL'}: {label}")
        failed += 0 if ok else 1
    print(f"\n{len(checks) - failed}/{len(checks)} checks passed (log: {args.log})")
    raise SystemExit(1 if failed else 0)


if __name__ == "__main__":
    main()
