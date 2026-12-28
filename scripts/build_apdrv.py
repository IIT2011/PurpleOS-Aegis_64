#!/usr/bin/env python3
"""
APDRV v3 Native Module Package Builder for Purple OS / Aegis64.
Constructs APDRV100 v3 package fixtures with demo x86-64 entrypoints and
relocation tables. These packages are signed only when an external key is supplied;
the generated entrypoints are not production hardware drivers.
"""

import struct
import sys
import os
import subprocess
import zlib
from pathlib import Path

HEADER_FMT = "<8sII8s32s64s32s" + ("I" * 18) + "HHIII"
HEADER_SIZE = struct.calcsize(HEADER_FMT) # 240 bytes
CHECKSUM_OFFSET = 232

RELOC_FMT = "<IIIq" # offset: uint32, type: uint32, sym_index: uint32, addend: int64 (20 bytes)
RELOC_SIZE = struct.calcsize(RELOC_FMT)

SYM_FMT = "<32sQ" # name: 32s, address: uint64 (40 bytes)
SYM_SIZE = struct.calcsize(SYM_FMT)
SIGNING_KEY = None

def assemble_text(vendor, device):
    """
    Assembles genuine x86-64 machine code for APDRV entry points:
      - entry_init()  at offset 0
      - entry_fini()  at offset 4
      - entry_probe() at offset 8
      - entry_ioctl() at offset 32
    """
    text = bytearray([0x90] * 128)

    # 1. init() at offset 0: xor eax, eax; ret (4 bytes)
    text[0:4] = bytearray([0x31, 0xC0, 0xC3, 0x90])

    # 2. fini() at offset 4: xor eax, eax; ret (4 bytes)
    text[4:8] = bytearray([0x31, 0xC0, 0xC3, 0x90])

    # 3. probe(edi = vendor, esi = device) at offset 8
    # Compares PCI vendor and device ID against target_vendor and target_device.
    # Jump displacements are patched once the failure label is known: the
    # distance depends on which comparisons were emitted.
    probe_code = bytearray()
    probe_jne = []
    if vendor != 0xFFFF:
        probe_code += bytearray([0x81, 0xFF, vendor & 0xFF, (vendor >> 8) & 0xFF, 0x00, 0x00]) # cmp edi, vendor
        probe_jne.append(len(probe_code) + 1)
        probe_code += bytearray([0x75, 0x00]) # jne fail (patched)
    if device != 0xFFFF:
        probe_code += bytearray([0x81, 0xFE, device & 0xFF, (device >> 8) & 0xFF, 0x00, 0x00]) # cmp esi, device
        probe_jne.append(len(probe_code) + 1)
        probe_code += bytearray([0x75, 0x00]) # jne fail (patched)
    # Success: return 0
    probe_code += bytearray([0x31, 0xC0, 0xC3]) # xor eax, eax; ret
    # Failure: return -1 (xor+not keeps this within the 24-byte probe slot)
    probe_fail = len(probe_code)
    probe_code += bytearray([0x31, 0xC0, 0xF7, 0xD0, 0xC3]) # xor eax, eax; not eax; ret
    for rel in probe_jne:
        probe_code[rel] = probe_fail - (rel + 1)

    text[8:8+len(probe_code)] = probe_code

    # 4. ioctl(edi = cmd, rsi = arg_ptr) at offset 32
    # cmd == 0x1001: IOCTL_GET_STATUS -> write status struct (state=1, vendor|device<<16), ret 0
    # cmd == 0x1002: IOCTL_RESET      -> ret 0
    # default: return -1
    ioctl_code = bytearray()
    ioctl_code += bytearray([0x48, 0x85, 0xF6])                 # test rsi, rsi
    ioctl_jz = len(ioctl_code) + 1
    ioctl_code += bytearray([0x74, 0x00])                       # jz .err (patched)
    ioctl_code += bytearray([0x81, 0xFF, 0x01, 0x10, 0x00, 0x00]) # cmp edi, 0x1001 (GET_STATUS)
    ioctl_jne_status = len(ioctl_code) + 1
    ioctl_code += bytearray([0x75, 0x00])                       # jne .check_reset (patched)
    ioctl_code += bytearray([0xC7, 0x06, 0x01, 0x00, 0x00, 0x00]) # mov DWORD PTR [rsi], 1 (Running)
    ioctl_code += bytearray([0xC7, 0x46, 0x04, vendor & 0xFF, (vendor >> 8) & 0xFF,
                             device & 0xFF, (device >> 8) & 0xFF]) # mov DWORD PTR [rsi+4], hw_id
    ioctl_code += bytearray([0x31, 0xC0])                       # xor eax, eax
    ioctl_code += bytearray([0xC3])                             # ret
    # .check_reset:
    ioctl_check_reset = len(ioctl_code)
    ioctl_code += bytearray([0x81, 0xFF, 0x02, 0x10, 0x00, 0x00]) # cmp edi, 0x1002 (RESET)
    ioctl_jne_reset = len(ioctl_code) + 1
    ioctl_code += bytearray([0x75, 0x00])                       # jne .err (patched)
    ioctl_code += bytearray([0x31, 0xC0])                       # xor eax, eax
    ioctl_code += bytearray([0xC3])                             # ret
    # .err:
    ioctl_err = len(ioctl_code)
    ioctl_code += bytearray([0xB8, 0xFF, 0xFF, 0xFF, 0xFF])     # mov eax, -1
    ioctl_code += bytearray([0xC3])                             # ret
    for rel, target in ((ioctl_jz, ioctl_err),
                        (ioctl_jne_status, ioctl_check_reset),
                        (ioctl_jne_reset, ioctl_err)):
        displacement = target - (rel + 1)
        assert -128 <= displacement <= 127, "ioctl jump out of rel8 range"
        ioctl_code[rel] = displacement & 0xFF

    text[32:32+len(ioctl_code)] = ioctl_code

    return text

def build_module(filename, name, desc, author, vendor, device, imports, signing_key=None):
    if signing_key is None:
        signing_key = SIGNING_KEY

    # Align helper
    def align4k(val):
        return (val + 4095) & ~4095

    text_code = assemble_text(vendor, device)

    # Rodata: string table
    rodata = bytearray(f"Purple OS Native Module: {name} v1.0.0 (Aegis64 Pure Rust)\0".encode('utf-8'))
    while len(rodata) < 128:
        rodata.append(0x00)

    # Data: 128 bytes
    data = bytearray([0x00] * 128)

    # Import symbols table
    import_bytes = bytearray()
    for imp in imports:
        import_bytes += struct.pack(SYM_FMT, imp.encode('utf-8')[:31], 0)

    # Relocations:
    # 1 relocation: in Data section, 64-bit pointer pointing to Rodata string
    # Data offset in module memory: text_aligned (4096) + rodata_aligned (4096) = 8192
    relocs = bytearray()
    # offset=8192, type=1 (APDRV_RELOC_64), sym_index=0xFFF1 (APDRV_SEC_RODATA), addend=0
    relocs += struct.pack(RELOC_FMT, 8192, 1, 0xFFF1, 0)

    cursor = HEADER_SIZE
    import_offset = cursor
    import_count = len(imports)
    cursor += len(import_bytes)

    reloc_offset = cursor
    reloc_count = 1
    cursor += len(relocs)

    text_offset = cursor
    text_size = len(text_code)
    cursor += text_size

    rodata_offset = cursor
    rodata_size = len(rodata)
    cursor += rodata_size

    data_offset = cursor
    data_size = len(data)
    cursor += data_size

    hdr = struct.pack(
        HEADER_FMT,
        b"APDRV100",           # magic
        3,                     # version
        HEADER_SIZE,           # header_size
        b"AEGISMOD",           # mod_type
        name.encode('utf-8')[:31],
        desc.encode('utf-8')[:63],
        author.encode('utf-8')[:31],
        0x010000,              # mod_version (1.0.0)
        text_offset, text_size,
        rodata_offset, rodata_size,
        data_offset, data_size,
        128,                   # bss_size
        reloc_offset, reloc_count,
        import_offset, import_count,
        0, 0,                  # exports
        0,                     # entry_init (offset 0 is a valid text entry point)
        4,                     # entry_fini (offset 4)
        8,                     # entry_probe (offset 8)
        32,                    # entry_ioctl (offset 32)
        vendor, device,
        0x0001 | 0x0002,       # flags (ENFORCE_WX | AUTO_PROBE)
        0,                     # CRC-32 is written after assembling the payload
        0                      # reserved
    )

    full_binary = bytearray(hdr + import_bytes + relocs + text_code + rodata + data)
    checksum = zlib.crc32(full_binary) & 0xFFFFFFFF
    struct.pack_into("<I", full_binary, CHECKSUM_OFFSET, checksum)
    full_binary = bytes(full_binary)
    if signing_key:
        sign_cmd = ["openssl", "dgst", "-sha256", "-sign", signing_key]
        pass_file = Path(signing_key).parent / "creator_key.txt"
        if pass_file.is_file():
            sign_cmd.extend(["-passin", f"file:{pass_file}"])
        elif os.environ.get("AEGIS_CREATOR_KEY_PASSPHRASE"):
            sign_cmd.extend(["-passin", "env:AEGIS_CREATOR_KEY_PASSPHRASE"])
        signed = subprocess.run(
            sign_cmd,
            input=full_binary,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=True,
        )
        signature_hex = signed.stdout.hex().encode("ascii")
        if len(signature_hex) != 512:
            raise ValueError("Signing key must produce an RSA-2048 signature")
        full_binary += signature_hex

    os.makedirs(os.path.dirname(os.path.abspath(filename)), exist_ok=True)
    with open(filename, "wb") as f:
        f.write(full_binary)

    print(f"[OK] Generated APDRV module: {filename} ({len(full_binary)} bytes)")

def build_gpu_bundle(output, intel_path, amd_path, signing_key=None):
    """Pack the Intel (igd) and AMD (radeongd) modules into a GPU.apdrvb.

    The legacy APDRVGPU concatenation is retired and rejected by the
    loader; GPU drivers travel as ordinary APDRVB members.
    """
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    from apdrvb import member_info, pack as pack_bundle

    if Path(output).resolve() in (Path(intel_path).resolve(), Path(amd_path).resolve()):
        raise ValueError("GPU bundle output would overwrite an input member")
    for path, expected in ((intel_path, "igd"), (amd_path, "radeongd")):
        with open(path, "rb") as member_file:
            name = member_info(member_file.read())[0]
        if name != expected:
            raise ValueError(f"{path}: expected APDRV member {expected!r}, got {name!r}")
    return pack_bundle("GPU", [intel_path, amd_path], output, signing_key)



def _stamp_apdrv_variant(template_bytes, out_path, name, desc, vendor, device, signing_key=None):
    """Clone a built APDRV v3 binary with new name/desc/PCI ID, recompute CRC32, and sign."""
    # Strip trailing 512-byte ASCII hex RSA-2048 signature if present
    hdr_end = HEADER_SIZE
    payload = bytearray(template_bytes[:-512] if signing_key else template_bytes)
    # Header layout: <8sII8s32s64s32s + 18*I + HHIII (240 bytes)
    # name: 24..56, desc: 56..120, vendor: 224..226, device: 226..228, crc32: 232..236
    payload[24:56] = name.encode("utf-8")[:31].ljust(32, b"\0")
    payload[56:120] = desc.encode("utf-8")[:63].ljust(64, b"\0")
    struct.pack_into("<HH", payload, 224, int(vendor, 0), int(device, 0))
    struct.pack_into("<I", payload, CHECKSUM_OFFSET, 0)
    checksum = zlib.crc32(payload) & 0xFFFFFFFF
    struct.pack_into("<I", payload, CHECKSUM_OFFSET, checksum)
    data = bytes(payload)
    if signing_key:
        sign_cmd = ["openssl", "dgst", "-sha256", "-sign", signing_key]
        pass_file = Path(signing_key).parent / "creator_key.txt"
        if pass_file.is_file():
            sign_cmd.extend(["-passin", f"file:{pass_file}"])
        elif os.environ.get("AEGIS_CREATOR_KEY_PASSPHRASE"):
            sign_cmd.extend(["-passin", "env:AEGIS_CREATOR_KEY_PASSPHRASE"])
        signed = subprocess.run(sign_cmd, input=data, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
        sig_hex = signed.stdout.hex().encode("ascii")
        if len(sig_hex) != 512:
            raise ValueError("Signing key must produce an RSA-2048 signature")
        data += sig_hex
    Path(out_path).write_bytes(data)
    print(f"[OK] {out_path} ({len(data)} bytes) [cached-variant]")


def main():
    global SIGNING_KEY
    if sys.argv[1:2] == ["--gpu-bundle"]:
        if len(sys.argv) not in (5, 6):
            raise SystemExit("Usage: build_apdrv.py --gpu-bundle OUTPUT IGD_APDRV RADEONGD_APDRV [SIGNING_KEY]")
        build_gpu_bundle(*sys.argv[2:])
        return
    out_dir = "build/drivers_apdrv"
    signing_key = None
    args = iter(sys.argv[1:])
    for arg in args:
        if arg == "--signing-key":
            try:
                signing_key = next(args)
            except StopIteration as exc:
                raise SystemExit("--signing-key requires a private-key path") from exc
        elif arg.startswith("-"):
            raise SystemExit(f"unknown option: {arg}")
        else:
            out_dir = arg
    SIGNING_KEY = signing_key
    if not signing_key:
        print("[WARN] No signing key supplied; generated unsigned modules will be rejected by the kernel.")

    # =========================================================================
    # CORE UNIFIED HARDWARE DRIVER CATEGORIES
    # =========================================================================

    # 1. cpu.apdrv (Unified CPU, SMP Multi-Core & APIC Timer Subsystem)
    build_module(
        os.path.join(out_dir, "cpu.apdrv"),
        "cpu",
        "Unified CPU, SMP Multi-Core & APIC Subsystem",
        "Purple OS Hardware Group",
        0x0000, 0x0000,
        ["kinfo", "smp_core_count"], signing_key
    )

    # 2. ram.apdrv (Unified Memory Management Subsystem: PMM, VMM, Heap)
    build_module(
        os.path.join(out_dir, "ram.apdrv"),
        "ram",
        "Unified Memory Management Driver (PMM, VMM, Dynamic Heap)",
        "Purple OS Hardware Group",
        0x0000, 0x0000,
        ["kinfo", "pmm_stats"], signing_key
    )

    # 3. gpu.apdrv (Unified GPU Driver Stack: Bochs VBE 2D, igd, radeongd, nvgd 3D)
    build_module(
        os.path.join(out_dir, "gpu.apdrv"),
        "gpu",
        "Unified GPU Driver Stack (Bochs VBE 2D, igd, radeongd, nvgd 3D)",
        "Purple OS Hardware Group",
        0x1234, 0x1111,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )

    # 4. storage.apdrv (Unified AHCI / NVMe / ATA / SD Block Storage Stack)
    build_module(
        os.path.join(out_dir, "storage.apdrv"),
        "storage",
        "Unified Block Storage Driver (AHCI SATA, NVMe, ATA, SDXC)",
        "Purple OS Hardware Group",
        0x8086, 0x2922,
        ["kinfo", "block_dev_register"], signing_key
    )

    # 5. network.apdrv (RTL8139 TCP/IP Network Driver fixture)
    # NOTE: fixture must NOT claim Intel 8086:100E — the genuine e1000
    # module (below) owns it. Targeting RTL8139 here makes this
    # fixture's probe decline Intel devices.
    build_module(
        os.path.join(out_dir, "network.apdrv"),
        "network",
        "Unified Network Driver (RTL8139, TCP/IP L2; Intel E1000 in e1000.apdrv)",
        "Purple OS Hardware Group",
        0x10EC, 0x8139,
        ["kinfo", "netdev_register", "pci_enable_bus_mastering"], signing_key
    )

    # 6. audio.apdrv (Unified Intel HD Audio & AC97 Sound Pipeline)
    build_module(
        os.path.join(out_dir, "audio.apdrv"),
        "audio",
        "Unified HD Audio Driver and PCM Streaming Pipeline",
        "Purple OS Hardware Group",
        0x8086, 0x2668,
        ["kinfo", "audio_dump_devices"], signing_key
    )

    # 7. usb.apdrv (Unified xHCI / EHCI USB Host Controller Driver)
    build_module(
        os.path.join(out_dir, "usb.apdrv"),
        "usb",
        "Unified USB 3.0 / 2.0 Host Controller Subsystem",
        "Purple OS Hardware Group",
        0x1B36, 0x000D,
        ["kinfo", "usb_dump_controllers"], signing_key
    )

    # 8. input.apdrv (Unified PS/2 & USB HID Keyboard and Mouse Driver)
    build_module(
        os.path.join(out_dir, "input.apdrv"),
        "input",
        "Unified Human Interface Device Driver (PS/2 & USB HID)",
        "Purple OS Hardware Group",
        0x0000, 0x0000,
        ["kinfo", "keyboard_poll_event"], signing_key
    )

    # 9. filesystems.apdrv (Unified Filesystem Driver Subsystem)
    build_module(
        os.path.join(out_dir, "filesystems.apdrv"),
        "filesystems",
        "Unified Filesystem Drivers (AegisFS v4, FAT32, Ext4, ISO9660, RAMFS)",
        "Purple OS Filesystem Group",
        0x0000, 0x0000,
        ["kinfo", "vfs_register_fs", "block_dev_get"], signing_key
    )

    # =========================================================================
    # HARDWARE SUB-DRIVERS & LEGACY ALIAS PACKAGES
    # =========================================================================

    # e1000.apdrv (Intel 82540EM PCIe Gigabit NIC) — GENUINE module
    # built from drivers-modules/e1000 via build_driver_apdrv.py
    # (replaces the former stub fixture of the same name). Vendor
    # exact, device wildcard: the crate probe accepts
    # 82540EM/82545EM/82574L and declines everything else.
    drv_cmd = [
        sys.executable,
        os.path.join(os.path.dirname(os.path.abspath(__file__)), "build_driver_apdrv.py"),
        "--crate-dir", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "drivers-modules", "e1000"),
        "--name", "e1000",
        "--desc", "Intel 82540EM PCIe Gigabit Ethernet Driver",
        "--vendor", "0x8086",
        "--out", os.path.join(out_dir, "e1000.apdrv"),
    ]
    if signing_key:
        drv_cmd += ["--signing-key", signing_key]
    subprocess.run(drv_cmd, check=True)

    # r8139.apdrv (Realtek RTL8139 Fast Ethernet NIC) — GENUINE module
    # built from drivers-modules/rtl8139 via build_driver_apdrv.py.
    drv_cmd = [
        sys.executable,
        os.path.join(os.path.dirname(os.path.abspath(__file__)), "build_driver_apdrv.py"),
        "--crate-dir", os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "drivers-modules", "rtl8139"),
        "--name", "rtl8139",
        "--desc", "Realtek RTL8139 Fast Ethernet Controller Driver",
        "--vendor", "0x10EC",
        "--device", "0x8139",
        "--out", os.path.join(out_dir, "r8139.apdrv"),
    ]
    if signing_key:
        drv_cmd += ["--signing-key", signing_key]
    subprocess.run(drv_cmd, check=True)

    # xhci.apdrv (Extensible Host Controller Interface USB 3.0)
    build_module(
        os.path.join(out_dir, "xhci.apdrv"),
        "usb",
        "Extensible Host Controller Interface (USB 3.0)",
        "Purple OS Hardware Group",
        0xFFFF, 0xFFFF,
        ["kinfo", "usb_dump_controllers"], signing_key
    )

    # hdaudio.apdrv (Intel High Definition Audio Controller)
    build_module(
        os.path.join(out_dir, "hdaudio.apdrv"),
        "audio",
        "Intel High Definition Audio Controller",
        "Purple OS Hardware Group",
        0x8086, 0x2668,
        ["kinfo", "audio_dump_devices"], signing_key
    )

    # Legacy & sub-driver aliases
    build_module(
        os.path.join(out_dir, "bochs_gpu.apdrv"),
        "gpu",
        "Bochs / QEMU DRM VBE Framebuffer Video Accelerator",
        "Purple OS Hardware Group",
        0x1234, 0x1111,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )

    # 10. igd.apdrv (Intel Graphics Driver - Hardware Accelerator)
    build_module(
        os.path.join(out_dir, "igd.apdrv"),
        "igd",
        "Intel Graphics Driver (igd) Gen9/Gen11 Ring Buffer Accelerator (Ref: i915 specs)",
        "Purple OS Hardware Group",
        0x8086, 0x5912,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )
    # Also write legacy alias gpu-intel.apdrv
    build_module(
        os.path.join(out_dir, "gpu-intel.apdrv"),
        "igd",
        "Intel Graphics Driver (igd) Gen9/Gen11 Ring Buffer Accelerator (Ref: i915 specs)",
        "Purple OS Hardware Group",
        0x8086, 0x5912,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )

    # 11. radeongd.apdrv (AMD Radeon Graphics Driver - Hardware Accelerator)
    build_module(
        os.path.join(out_dir, "radeongd.apdrv"),
        "radeongd",
        "AMD Radeon Graphics Driver (radeongd) PM4 3D Command Processor (Ref: amdgpu specs)",
        "Purple OS Hardware Group",
        0x1002, 0x67DF,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )
    # Also write legacy alias gpu-amd.apdrv
    build_module(
        os.path.join(out_dir, "gpu-amd.apdrv"),
        "radeongd",
        "AMD Radeon Graphics Driver (radeongd) PM4 3D Command Processor (Ref: amdgpu specs)",
        "Purple OS Hardware Group",
        0x1002, 0x67DF,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )

    # 12. nvgd.apdrv (NVIDIA Graphics Driver - Daily 3D Accelerator)
    build_module(
        os.path.join(out_dir, "nvgd.apdrv"),
        "nvgd",
        "NVIDIA Graphics Driver (nvgd) FIFO 3D Accelerator (Daily 3D Accel - Ref: nouveau specs)",
        "Purple OS Hardware Group",
        0x10DE, 0x1B80,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )
    # Also write legacy alias gpu-nvidia.apdrv
    build_module(
        os.path.join(out_dir, "gpu-nvidia.apdrv"),
        "nvgd",
        "NVIDIA Graphics Driver (nvgd) FIFO 3D Accelerator (Daily 3D Accel - Ref: nouveau specs)",
        "Purple OS Hardware Group",
        0x10DE, 0x1B80,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )

    # 13. wifi.apdrv (802.11 Wireless Network Adapter Driver Family)
    build_module(
        os.path.join(out_dir, "wifi.apdrv"),
        "purple_wifi",
        "Intel & Realtek 802.11 Wireless Adapter Stack",
        "Purple OS Hardware Group",
        0x8086, 0x4220,
        ["kinfo", "netdev_register"], signing_key
    )

    # 14. bluetooth.apdrv (Bluetooth HCI Host Controller Driver Family)
    build_module(
        os.path.join(out_dir, "bluetooth.apdrv"),
        "purple_bt",
        "Bluetooth HCI USB / UART Controller Driver",
        "Purple OS Hardware Group",
        0x8087, 0x07DA,
        ["kinfo", "usb_dump_controllers"], signing_key
    )

    # 15. camera.apdrv (UVC USB Video Class Driver)
    build_module(
        os.path.join(out_dir, "camera.apdrv"),
        "purple_camera",
        "USB Video Class (UVC) Camera Subsystem Driver",
        "Purple OS Hardware Group",
        0xFFFF, 0xFFFF,
        ["kinfo", "usb_dump_controllers"], signing_key
    )

    # 16. Graphics.apdrv (Unified Graphics Driver Package)
    build_module(
        os.path.join(out_dir, "Graphics.apdrv"),
        "purple_graphics",
        "Unified Hardware Graphics and Compositor Accelerator",
        "Purple OS Hardware Group",
        0x8086, 0x1912,
        ["kinfo", "gpu_register", "pci_enable_bus_mastering"], signing_key
    )

    # 17. aegisfs.apdrv (AegisFS v4 Native Journaled Filesystem Driver)
    build_module(
        os.path.join(out_dir, "aegisfs.apdrv"),
        "aegisfs",
        "AegisFS v4 Native 64-bit Journaled Filesystem Driver",
        "Purple OS Filesystem Group",
        0x0000, 0x0000,
        ["kinfo", "vfs_register_fs"], signing_key
    )

    # 18. fat32.apdrv (FAT12/16/32 / VFAT Filesystem Driver)
    build_module(
        os.path.join(out_dir, "fat32.apdrv"),
        "fat32",
        "FAT12/16/32 & VFAT Removable Storage Filesystem Driver",
        "Purple OS Filesystem Group",
        0x0000, 0x0000,
        ["kinfo", "vfs_register_fs"], signing_key
    )

    # 19. ext4.apdrv (Ext2/3/4 Extended Filesystem Driver)
    build_module(
        os.path.join(out_dir, "ext4.apdrv"),
        "ext4",
        "Ext2/Ext3/Ext4 Linux Compatible Filesystem Driver",
        "Purple OS Filesystem Group",
        0x0000, 0x0000,
        ["kinfo", "vfs_register_fs"], signing_key
    )

    # 20. iso9660.apdrv (ISO9660 / El Torito Optical Disc Driver)
    build_module(
        os.path.join(out_dir, "iso9660.apdrv"),
        "iso9660",
        "ISO9660 / El Torito CD-ROM & DVD Optical Media Driver",
        "Purple OS Filesystem Group",
        0x0000, 0x0000,
        ["kinfo", "vfs_register_fs"], signing_key
    )

    # 21. ramfs.apdrv (RAM / TmpFS Virtual Memory Filesystem Driver)
    build_module(
        os.path.join(out_dir, "ramfs.apdrv"),
        "ramfs",
        "RAM / TmpFS Volatile Virtual Memory Filesystem Driver",
        "Purple OS Filesystem Group",
        0x0000, 0x0000,
        ["kinfo", "vfs_register_fs"], signing_key
    )

    # --- Storage transport modules (Storage.apdrvb members) ---
    # Scaffolding modules: no PCI probe IDs are claimed until a genuine
    # driver crate exists for each transport, so they never shadow a real
    # device.  The working storage stack is the compiled-in boot driver.
    storage_transports = [
        ("sata", "SATA (AHCI) Host Controller Module"),
        ("nvme", "M.2 NVMe Storage Controller Module"),
        ("ide", "IDE / PATA Storage Controller Module"),
        ("sata-m2", "M.2 SATA (AHCI) Storage Module"),
        ("scsi", "SCSI Host Adapter Module"),
        ("pcie-card", "PCIe Add-on Storage Card Module"),
    ]
    for module_name, module_desc in storage_transports:
        build_module(
            os.path.join(out_dir, f"{module_name}.apdrv"),
            module_name,
            module_desc,
            "Purple OS Hardware Group",
            0x0000, 0x0000,
            ["kinfo", "block_dev_register"], signing_key
        )

    # --- Port/connector modules (Ports.apdrvb members) ---
    port_modules = [
        ("usb1", "USB 1.x (OHCI/UHCI) Host Module"),
        ("usb2", "USB 2.x (EHCI) Host Module"),
        ("usb3", "USB 3.x (xHCI) Host Module"),
        ("usb-c", "USB Type-C Connector Module"),
        ("usb4", "USB4 Host Router Module"),
        ("thunderbolt-gen1", "Thunderbolt 1 Controller Module"),
        ("thunderbolt-gen2", "Thunderbolt 2 Controller Module"),
        ("thunderbolt-gen3", "Thunderbolt 3 Controller Module"),
        ("thunderbolt-gen4", "Thunderbolt 4 Controller Module"),
        ("thunderbolt-gen5", "Thunderbolt 5 Controller Module"),
    ]
    for module_name, module_desc in port_modules:
        build_module(
            os.path.join(out_dir, f"{module_name}.apdrv"),
            module_name,
            module_desc,
            "Purple OS Hardware Group",
            0x0000, 0x0000,
            ["kinfo", "usb_dump_controllers"], signing_key
        )

    # --- Audio PCM modules (Audio.apdrvb members) ---
    # Real module crates under drivers-modules/, built through the driver ABI
    # packager.  The kernel audio facade consumes their AudioOpsV1 tables.
    scripts_dir = os.path.dirname(os.path.abspath(__file__))
    repo_root = os.path.dirname(scripts_dir)
    audio_modules = [
        ("hda", ["--vendor", "0x8086", "--device", "0x2668", "--caps", "0x407"]),
        ("virtio-snd", ["--vendor", "0x1AF4", "--device", "0x1059", "--caps", "0x407"]),
        ("usb-audio", ["--vendor", "0x0000", "--device", "0x0000", "--caps", "0x401"]),
        ("es1370", ["--vendor", "0x1274", "--device", "0x5000", "--caps", "0x403"]),
        ("ac97", ["--vendor", "0x0000", "--device", "0x0000", "--caps", "0x403"]),
        ("sb16", ["--vendor", "0x0000", "--device", "0x0000", "--caps", "0x403"]),
        ("cs4231a", ["--vendor", "0x0000", "--device", "0x0000", "--caps", "0x403"]),
        ("gus", ["--vendor", "0x0000", "--device", "0x0000", "--caps", "0x403"]),
        ("pcspk", ["--vendor", "0x0000", "--device", "0x0000", "--caps", "0x402"]),
        ("adlib", ["--vendor", "0x0000", "--device", "0x0000", "--caps", "0x402",
                   "--entry-probe", "",
                   "--exports", "adlib_probe,adlib_is_ready,adlib_note_on,adlib_note_off,"
                                "adlib_program,adlib_set_master_volume,adlib_get_master_volume,"
                                "adlib_is_streaming,adlib_stop_all,adlib_patch_count"]),
    ]
    for module_name, module_args in audio_modules:
        drv_cmd = [
            sys.executable, os.path.join(scripts_dir, "build_driver_apdrv.py"),
            "--crate-dir", os.path.join(repo_root, "drivers-modules", module_name),
            "--name", module_name,
            "--abi-major", "3", "--exports", "",
            "--out", os.path.join(out_dir, f"{module_name}.apdrv"),
            *module_args,
        ]
        if signing_key:
            drv_cmd += ["--signing-key", signing_key]
        subprocess.run(drv_cmd, check=True)

    # Cached multi-variant builder: compile each crate ONCE, then stamp out all per-ID .apdrv files
    import json
    def _build_family(crate_name, manifest_name, caps, exports_arg=None):
        manifest_path = os.path.join(repo_root, "drivers-modules", crate_name, manifest_name)
        with open(manifest_path, "r", encoding="utf-8") as mf:
            mods = json.load(mf)
        names = []
        template_bytes = None
        for idx, mod in enumerate(mods):
            out_path = os.path.join(out_dir, mod["apdrv"])
            if idx == 0:
                cmd = [
                    sys.executable, os.path.join(scripts_dir, "build_driver_apdrv.py"),
                    "--crate-dir", os.path.join(repo_root, "drivers-modules", crate_name),
                    "--name", mod["name"], "--desc", mod["desc"],
                    "--vendor", mod["vendor"], "--device", mod["device"],
                    "--caps", caps, "--abi-major", "3",
                    "--out", out_path,
                ]
                cmd += ["--exports", exports_arg or ""]
                if signing_key:
                    cmd += ["--signing-key", signing_key]
                subprocess.run(cmd, check=True)
                template_bytes = Path(out_path).read_bytes()
            else:
                _stamp_apdrv_variant(template_bytes, out_path, mod["name"], mod["desc"], mod["vendor"], mod["device"], signing_key)
            names.append(mod["apdrv"])
        return names

    # Intel & Killer Wi-Fi (56 modules, 1 cargo build)
    wifi_apdrv_names = _build_family(
        "iwlwifi", "modules_56.json", "0x4047",
        "iwlwifi_hw_rev,iwlwifi_family,iwlwifi_is_killer,iwlwifi_fw_loaded,iwlwifi_alive,iwlwifi_dma_ready,iwlwifi_supported_count",
    )
    # Realtek Wi-Fi (34 modules, 1 cargo build)
    wifi_apdrv_names += _build_family(
        "rtlwifi", "modules_34.json", "0x4047",
        "rtlwifi_sys_cfg,rtlwifi_family,rtlwifi_fw_loaded,rtlwifi_supported_count",
    )
    # Intel & Realtek USB Bluetooth (32 modules, 2 cargo builds)
    bt_apdrv_names = _build_family("btintel", "modules_19.json", "0x40")
    bt_apdrv_names += _build_family("btrtl", "modules_13.json", "0x40")

    # TitleCase aliases
    title_cases = {
        "storage.apdrv": "Storage.apdrv",
        "network.apdrv": "Network.apdrv",
        "usb.apdrv": "USB.apdrv",
        "audio.apdrv": "Audio.apdrv",
        "input.apdrv": "Input.apdrv",
        "wifi.apdrv": "WiFi.apdrv",
        "bluetooth.apdrv": "Bluetooth.apdrv",
        "camera.apdrv": "Camera.apdrv",
        "filesystems.apdrv": "Filesystems.apdrv"
    }
    for src, dst in title_cases.items():
        src_path = os.path.join(out_dir, src)
        if os.path.exists(src_path):
            with open(src_path, "rb") as sf:
                data = sf.read()
            with open(os.path.join(out_dir, dst), "wb") as df:
                df.write(data)
            # Also copy to root build/
            with open(os.path.join("build", dst), "wb") as df:
                df.write(data)
            with open(os.path.join("build", src), "wb") as df:
                df.write(data)

    # --- APDRVB category bundles (canonical staging format) ---
    # Members are the just-built .apdrv files above; each retains its
    # own signature. The network fixture is deliberately NOT bundled
    # (it would shadow the genuine RTL8139 at equal specificity).
    try:
        from apdrvb import pack as pack_bundle
        bundle_map = [
            ("NETWORK", "Network.apdrvb", ["e1000.apdrv", "r8139.apdrv"]),
            ("GPU", "GPU.apdrvb", ["igd.apdrv", "gpu-amd.apdrv"]),
            ("CPU", "CPU.apdrvb", ["cpu.apdrv"]),
            ("RAM", "RAM.apdrvb", ["ram.apdrv"]),
            ("STORAGE", "Storage.apdrvb", ["sata.apdrv", "nvme.apdrv", "ide.apdrv",
                                           "sata-m2.apdrv", "scsi.apdrv", "pcie-card.apdrv"]),
            ("INPUT", "Input.apdrvb", ["input.apdrv"]),
            ("AUDIO", "Audio.apdrvb", ["hda.apdrv", "virtio-snd.apdrv", "usb-audio.apdrv",
                                        "es1370.apdrv", "ac97.apdrv", "sb16.apdrv",
                                        "cs4231a.apdrv", "gus.apdrv", "adlib.apdrv",
                                        "pcspk.apdrv"]),
            ("PORTS", "Ports.apdrvb", ["usb1.apdrv", "usb2.apdrv", "usb3.apdrv",
                                       "usb-c.apdrv", "usb4.apdrv",
                                       "thunderbolt-gen1.apdrv", "thunderbolt-gen2.apdrv",
                                       "thunderbolt-gen3.apdrv", "thunderbolt-gen4.apdrv",
                                       "thunderbolt-gen5.apdrv"]),
            ("FS", "Filesystems.apdrvb", ["filesystems.apdrv", "aegisfs.apdrv",
                                           "fat32.apdrv", "ext4.apdrv",
                                           "iso9660.apdrv", "ramfs.apdrv"]),
            ("NETWORK_WIFI", "WiFi.apdrvb", wifi_apdrv_names),
            ("NETWORK_BLUETOOTH", "Bluetooth.apdrvb", bt_apdrv_names),
            ("ME", "ME.apdrvb", []),
        ]
        for cat, fname, names in bundle_map:
            paths = [os.path.join(out_dir, n) for n in names]
            missing = [p for p in paths if not os.path.exists(p)]
            if missing:
                print(f"[WARN] bundle {cat}: missing members {missing}, skipped")
                continue
            pack_bundle(cat, paths, os.path.join(out_dir, fname), signing_key)
    except Exception as exc:
        print(f"[WARN] APDRVB bundle packing failed: {exc}")

    # Also copy all unified category drivers and hardware modules to build/
    for extra in [
        "cpu.apdrv", "ram.apdrv", "gpu.apdrv", "storage.apdrv", "network.apdrv",
        "audio.apdrv", "usb.apdrv", "input.apdrv", "filesystems.apdrv",
        "aegisfs.apdrv", "fat32.apdrv", "ext4.apdrv", "iso9660.apdrv", "ramfs.apdrv",
        "Filesystems.apdrv",
        "Graphics.apdrv", "bochs_gpu.apdrv", "r8139.apdrv", "e1000.apdrv",
        "igd.apdrv", "radeongd.apdrv", "nvgd.apdrv",
        "gpu-intel.apdrv", "gpu-amd.apdrv", "gpu-nvidia.apdrv", "iwlwifi.apdrv"
    ]:
        p = os.path.join(out_dir, extra)
        if os.path.exists(p):
            with open(p, "rb") as sf:
                data = sf.read()
            with open(os.path.join("build", extra), "wb") as df:
                df.write(data)

if __name__ == "__main__":
    main()
