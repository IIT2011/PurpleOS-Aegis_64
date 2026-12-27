#!/usr/bin/env python3
"""Build a UEFI-bootable Purple OS Aegis64 Live USB ISO (.iso) + raw USB GPT (.img).

The generated ISO contains:
  - El Torito UEFI boot image (`boot/efiboot.img` with `EFI/BOOT/BOOTX64.EFI`)
  - `EFI/BOOT/BOOTX64.EFI` (signed Aegisx64.efi bootloader)
  - `aegisfs-v4-system.img` (AegisFS v4 system image containing `/System/Kernel`
    and all 5 Ring-3 `.apapplication` bundles: terminal, purple.files,
    purple.settings, purple.monitor, purple.edit + signed trust.policy)
  - `README-USB-BOOT.txt`

Usage (with your real Creator & publisher keys):
  python3 scripts/build_live_usb_iso.py \\
      --creator-key ~/.purpleos-keys/creator_private_key.pem \\
      --out-iso build/PurpleOS-Aegis64-UEFI.iso \\
      --out-usb build/PurpleOS-Aegis64-USB.img
"""

from __future__ import annotations

import argparse
import os
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_APPS_DIR = ROOT.parent / "Aegis_Purple-Applications" / "applications"

APP_SPECS = [
    ("terminal", "Purple Terminal", "purple-terminal", "780", "480", "6", True, "terminal_publisher.pem"),
    ("purple.files", "Purple Files", "purple-files", "920", "560", "6", True, "purple_files_publisher.pem"),
    ("purple.settings", "Purple Settings", "purple-settings", "822", "508", "6", True, "purple_settings_publisher.pem"),
    ("purple.monitor", "Purple System Monitor", "purple-monitor", "840", "540", "2", False, "purple_monitor_publisher.pem"),
    ("purple.edit", "Purple Edit", "purple-edit", "900", "560", "6", True, "purple_edit_publisher.pem"),
]


def run(cmd: list[str], env: dict[str, str] | None = None, cwd: Path | None = None) -> None:
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True, env=env, cwd=cwd or ROOT)


def pub_hex_from_key(key_path: Path) -> str:
    der = subprocess.check_output(
        ["openssl", "pkey", "-in", str(key_path), "-pubout", "-outform", "DER"]
    )
    return der[-32:].hex()


def resolve_publisher_key(key_dir: Path, filename: str, fallback: Path | None) -> Path:
    cand = key_dir / filename
    if cand.is_file():
        return cand
    if fallback is not None and fallback.is_file():
        return fallback
    raise FileNotFoundError(f"Missing publisher key: {cand}")


def build_ring3_elfs(apps_dir: Path) -> None:
    workspace = apps_dir.parent
    sdk_ld = ROOT / "sdk/aegis-sdk/build/common/purple_gui.ld"
    env = os.environ.copy()
    env["RUSTFLAGS"] = (
        f"-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 "
        f"-C link-arg=-T{sdk_ld} -C link-arg=-nostdlib -C link-arg=-static "
        f"-C link-arg=-z -C link-arg=max-page-size=4096"
    )
    run(
        [
            "cargo", "build", "--release", "--target", "x86_64-unknown-none",
            "-p", "purple-terminal",
            "-p", "purple-files",
            "-p", "purple-settings",
            "-p", "purple-monitor",
            "-p", "purple-edit",
        ],
        env=env,
        cwd=workspace,
    )
    for _, _, crate_name, *_ in APP_SPECS:
        src = workspace / "target/x86_64-unknown-none/release" / crate_name
        dst_dir = apps_dir / crate_name / "build"
        dst_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst_dir / f"{crate_name}.elf")


def write_iso_fallback(iso_root: Path, efiboot_img: Path, out_iso: Path) -> None:
    """Minimal pure-Python ISO-9660 + El Torito UEFI bootable ISO writer."""
    SECTOR = 2048

    def pad_sector(data: bytes) -> bytes:
        rem = len(data) % SECTOR
        return data if rem == 0 else data + b"\x00" * (SECTOR - rem)

    def iso_both_u16(v: int) -> bytes:
        return struct.pack("<H", v) + struct.pack(">H", v)

    def iso_both_u32(v: int) -> bytes:
        return struct.pack("<I", v) + struct.pack(">I", v)

    def dir_record(name_bytes: bytes, lba: int, size: int, is_dir: bool) -> bytes:
        flags = 0x02 if is_dir else 0x00
        rec_len = 33 + len(name_bytes)
        if rec_len % 2 == 1:
            rec_len += 1
        rec = bytearray(rec_len)
        rec[0] = rec_len
        rec[2:10] = iso_both_u32(lba)
        rec[10:18] = iso_both_u32(size)
        rec[18:25] = bytes([126, 12, 26, 0, 0, 0, 0])  # 2026-12-26
        rec[25] = flags
        rec[28:32] = iso_both_u16(1)
        rec[32] = len(name_bytes)
        rec[33 : 33 + len(name_bytes)] = name_bytes
        return bytes(rec)

    # Collect root-level files (keep flat ISO-9660 names clean for maximum UEFI compatibility)
    files: list[tuple[str, bytes]] = []
    for p in sorted(iso_root.iterdir()):
        if p.is_file():
            iso_name = p.name.upper() + ";1"
            files.append((iso_name, p.read_bytes()))

    efi_bytes = efiboot_img.read_bytes()
    files.append(("EFIBOOT.IMG;1", efi_bytes))

    # Layout:
    # 0..15  : System Area (32 KiB zeros)
    # 16     : Primary Volume Descriptor (PVD)
    # 17     : Boot Record Volume Descriptor (El Torito)
    # 18     : Volume Descriptor Set Terminator
    # 19     : El Torito Boot Catalog (EFI platform 0xEF)
    # 20     : Root Directory
    # 21..   : File payloads (including EFIBOOT.IMG)
    cur_lba = 21
    file_entries: list[tuple[str, int, int, bytes]] = []
    efiboot_lba = 0
    for iso_name, payload in files:
        lba = cur_lba
        if iso_name == "EFIBOOT.IMG;1":
            efiboot_lba = lba
        padded = pad_sector(payload)
        file_entries.append((iso_name, lba, len(payload), padded))
        cur_lba += len(padded) // SECTOR

    total_sectors = cur_lba

    # Build Root Directory sector
    root_dir = bytearray()
    root_dir += dir_record(b"\x00", 20, SECTOR, True)
    root_dir += dir_record(b"\x01", 20, SECTOR, True)
    for iso_name, lba, size, _ in file_entries:
        root_dir += dir_record(iso_name.encode("ascii"), lba, size, False)
    assert len(root_dir) <= SECTOR, "Root directory overflowed 1 sector"
    root_dir_sec = pad_sector(bytes(root_dir))

    # Primary Volume Descriptor (sector 16)
    pvd = bytearray(SECTOR)
    pvd[0] = 1
    pvd[1:6] = b"CD001"
    pvd[6] = 1
    pvd[8:40] = b"PURPLE_OS_AEGIS64".ljust(32, b" ")
    pvd[40:72] = b"PURPLEOS_AEGIS64".ljust(32, b" ")
    pvd[80:88] = iso_both_u32(total_sectors)
    pvd[120:124] = iso_both_u16(1)
    pvd[124:128] = iso_both_u16(1)
    pvd[128:132] = iso_both_u16(SECTOR)
    pvd[156:190] = dir_record(b"\x00", 20, SECTOR, True)

    # El Torito Boot Record Volume Descriptor (sector 17)
    brvd = bytearray(SECTOR)
    brvd[0] = 0
    brvd[1:6] = b"CD001"
    brvd[6] = 1
    brvd[7:39] = b"EL TORITO SPECIFICATION".ljust(32, b"\x00")
    brvd[71:75] = struct.pack("<I", 19)  # Boot catalog LBA

    # Volume Descriptor Set Terminator (sector 18)
    term = bytearray(SECTOR)
    term[0] = 255
    term[1:6] = b"CD001"
    term[6] = 1

    # El Torito Boot Catalog (sector 19) — UEFI (Platform ID 0xEF)
    cat = bytearray(SECTOR)
    # Validation Entry (32 bytes)
    cat[0] = 0x01
    cat[1] = 0xEF  # EFI Platform
    cat[30] = 0x55
    cat[31] = 0xAA
    words = struct.unpack("<16H", bytes(cat[:32]))
    cksum = (-sum(words)) & 0xFFFF
    struct.pack_into("<H", cat, 28, cksum)
    # Initial/Default Entry (32 bytes at offset 32)
    cat[32] = 0x88  # Bootable
    cat[33] = 0x00  # No emulation
    efi_sectors_512 = min((len(efi_bytes) + 511) // 512, 0xFFFF)
    struct.pack_into("<H", cat, 38, efi_sectors_512)
    struct.pack_into("<I", cat, 40, efiboot_lba)

    out_iso.parent.mkdir(parents=True, exist_ok=True)
    with out_iso.open("wb") as f:
        f.write(b"\x00" * (16 * SECTOR))
        f.write(pvd)
        f.write(brvd)
        f.write(term)
        f.write(cat)
        f.write(root_dir_sec)
        for _, _, _, padded in file_entries:
            f.write(padded)


def main() -> None:
    ap = argparse.ArgumentParser(description="Build Purple OS Aegis64 Live USB ISO + AegisFS v4 .img")
    ap.add_argument("--creator-key", required=True, help="Path to Creator RSA-2048 private key PEM")
    ap.add_argument("--publisher-key", help="Optional single Ed25519 publisher key PEM (fallback for all apps)")
    ap.add_argument("--apps-dir", default=str(DEFAULT_APPS_DIR), help="Path to Aegis_Purple-Applications/applications")
    ap.add_argument("--skip-app-build", action="store_true", help="Skip cargo build of Ring-3 ELFs")
    ap.add_argument("--out-iso", default=str(ROOT / "build/PurpleOS-Aegis64-UEFI.iso"))
    ap.add_argument("--out-usb", default=str(ROOT / "build/PurpleOS-Aegis64-USB.img"))
    ap.add_argument("--out-aegisfs", default=str(ROOT / "build/aegisfs-v4-system.img"))
    ap.add_argument("--development", action="store_true", help="Build development UEFI loader")
    args = ap.parse_args()

    creator_key = Path(args.creator_key).resolve()
    key_dir = creator_key.parent
    fallback_pub = Path(args.publisher_key).resolve() if args.publisher_key else None
    apps_dir = Path(args.apps_dir).resolve()

    if not args.skip_app_build:
        build_ring3_elfs(apps_dir)

    with tempfile.TemporaryDirectory(prefix="purple_iso_") as tmp:
        tmp_path = Path(tmp)
        apps_stage = tmp_path / "apps"
        apps_stage.mkdir()

        # 1. Pack & sign all 5 Ring-3 .apapplication bundles + trust.policy
        policy_lines = ["APTRUST1"]
        for app_id, name, crate_name, w, h, caps, need_shell, key_file in APP_SPECS:
            pub_key = resolve_publisher_key(key_dir, key_file, fallback_pub)
            elf = apps_dir / crate_name / "build" / f"{crate_name}.elf"
            out_pkg = apps_stage / f"{app_id}.apapplication"
            cmd = [
                sys.executable, str(ROOT / "scripts/package_gui_app.py"), "pack",
                "--id", app_id, "--name", name, "--version", "0.5.0",
                "--key", str(pub_key), "--width", w, "--height", h,
            ]
            if need_shell:
                cmd.append("--shell")
            cmd.extend([str(elf), str(out_pkg)])
            run(cmd)
            policy_lines.append(f"{app_id} {pub_hex_from_key(pub_key)} {caps} 2")

        policy_path = apps_stage / "trust.policy"
        policy_path.write_text("\n".join(policy_lines) + "\n")
        run([sys.executable, str(ROOT / "scripts/package_gui_app.py"), "sign-policy", str(policy_path), "--key", str(creator_key)])

        # 2. Generate signed cmd.dtbase & UEFI loader + signed kernel
        env = os.environ.copy()
        env["AEGIS_CREATOR_PRIVATE_KEY"] = str(creator_key)
        run([sys.executable, str(ROOT / "scripts/generate_cmd_dtbase.py"), str(ROOT / "build/cmd.dtbase")], env=env)

        efi_cmd = [
            sys.executable, str(ROOT / "scripts/build_aegis_efi.py"),
            "--build-kernel", "--signing-key", str(creator_key),
        ]
        if args.development:
            efi_cmd.append("--development")
        run(efi_cmd, env=env)

        # 3. Format AegisFS v4 system image containing all 5 system apps
        out_aegisfs = Path(args.out_aegisfs).resolve()
        out_aegisfs.parent.mkdir(parents=True, exist_ok=True)
        run([
            sys.executable, str(ROOT / "build/mkaegisfs_disk"), str(out_aegisfs),
            "--applications-dir", str(apps_stage),
            "--kernel", str(ROOT / "target/x86_64-unknown-none/debug/aegis64"),
            "--kernel-signature", str(ROOT / "target/kernel.sig"),
        ])

        # 4. Build raw UEFI GPT USB image + FAT32 ESP image
        out_usb = Path(args.out_usb).resolve()
        out_usb.parent.mkdir(parents=True, exist_ok=True)
        esp_img = tmp_path / "efiboot.img"
        usb_cmd = [
            sys.executable, str(ROOT / "scripts/build_uefi_disk.py"),
            "--system-disk", str(out_aegisfs),
            str(out_usb), str(esp_img),
        ]
        if args.development:
            usb_cmd.insert(2, "--development")
        run(usb_cmd)

        # 5. Stage ISO root with AegisFS v4 .img + README + EFI boot image
        iso_root = tmp_path / "iso_root"
        iso_root.mkdir()
        shutil.copy2(out_aegisfs, iso_root / "aegisfs-v4-system.img")
        (iso_root / "README-USB-BOOT.txt").write_text(
            "Purple OS Aegis64 — Bare-Metal UEFI USB Boot Package\n"
            "====================================================\n"
            "Contents:\n"
            "  - EFIBOOT.IMG / EFI/BOOT/BOOTX64.EFI : Signed Aegisx64 UEFI Loader\n"
            "  - aegisfs-v4-system.img              : AegisFS v4 System Image with:\n"
            "      * terminal.apapplication        (Purple Terminal)\n"
            "      * purple.files.apapplication    (Purple Files)\n"
            "      * purple.settings.apapplication (Purple Settings)\n"
            "      * purple.monitor.apapplication  (Purple System Monitor)\n"
            "      * purple.edit.apapplication     (Purple Edit)\n\n"
            "Laptop Boot Checklist:\n"
            "  1. Disable Secure Boot in BIOS/UEFI (or enroll your Creator key).\n"
            "  2. Flash PurpleOS-Aegis64-USB.img (recommended for persistent AegisFS v4)\n"
            "     or PurpleOS-Aegis64-UEFI.iso using BalenaEtcher, Rufus (DD mode), or:\n"
            "       sudo dd if=PurpleOS-Aegis64-USB.img of=/dev/sdX bs=4M status=progress conv=fsync\n"
            "  3. Select the USB drive in your laptop's UEFI Boot Menu (F12 / Esc / F2).\n"
        )

        out_iso = Path(args.out_iso).resolve()
        out_iso.parent.mkdir(parents=True, exist_ok=True)
        xorriso = shutil.which("xorriso")
        if xorriso:
            efi_dir = iso_root / "EFI/BOOT"
            efi_dir.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / "target/Aegisx64.efi", efi_dir / "BOOTX64.EFI")
            boot_dir = iso_root / "boot"
            boot_dir.mkdir(parents=True, exist_ok=True)
            shutil.copy2(esp_img, boot_dir / "efiboot.img")
            run([
                xorriso, "-as", "mkisofs",
                "-V", "PURPLEOS_AEGIS64",
                "-J", "-R",
                "-e", "boot/efiboot.img",
                "-no-emul-boot",
                "-o", str(out_iso),
                str(iso_root),
            ])
        else:
            write_iso_fallback(iso_root, esp_img, out_iso)

        print(f"\n[OK] AegisFS v4 image : {out_aegisfs} ({out_aegisfs.stat().st_size // (1024*1024)} MiB)")
        print(f"[OK] UEFI Bootable ISO: {out_iso} ({out_iso.stat().st_size // (1024*1024)} MiB)")
        print(f"[OK] Raw USB GPT Image: {out_usb} ({out_usb.stat().st_size // (1024*1024)} MiB)")


if __name__ == "__main__":
    main()
