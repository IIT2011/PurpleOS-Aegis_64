#!/usr/bin/env python3
"""Generate a ZMET v1 metadata blob for ZYRIX from an app.toml manifest.

Usage:
  python3 scripts/zyrix_zmet.py --app-toml <path/to/app.toml> \
      --elf <path/to/app.elf> --publisher-key <ed25519.pem> \
      --out <metadata.bin> [--stack BYTES]

The app.toml `[zyrix]` section supplies min_abi/min_kernel/license/
dependencies; bundle caps/priority come from the top-level fields.
Feed the output to package_gui_app.py with `--metadata`.
"""

import argparse
import hashlib
import struct
import sys
import tomllib
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from package_gui_app import executable  # noqa: E402

OP_CODES = {"==": 1, ">": 2, ">=": 3, "<": 4, "<=": 5}


def parse_version(text):
    parts = [int(x) for x in str(text).split(".")]
    parts += [0] * (3 - len(parts))
    return tuple(parts[:3]) + (0,)


def parse_dependency(entry):
    """Dependency entries: 'id', 'id>=1.2.3', 'id==1.2.3', ..."""
    for op in (">=", "<=", "==", ">", "<"):
        if op in entry:
            pid, ver = entry.split(op, 1)
            return pid.strip(), OP_CODES[op], parse_version(ver.strip())
    return entry.strip(), 0, (0, 0, 0, 0)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--app-toml", required=True, type=Path)
    ap.add_argument("--elf", required=True, type=Path)
    ap.add_argument("--publisher-key", required=True, type=Path)
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--stack", type=int, default=262144)
    args = ap.parse_args()

    toml = tomllib.loads(args.app_toml.read_text())
    zy = toml.get("zyrix", {})
    pkg_id = toml["id"]
    version = parse_version(toml.get("version", "0.0.0"))
    caps = int(str(toml.get("capabilities", "0x02")), 16)
    prio = int(toml.get("priority", 1))

    from cryptography.hazmat.primitives.serialization import (
        Encoding,
        PublicFormat,
        load_pem_private_key,
    )

    key = load_pem_private_key(args.publisher_key.read_bytes(), password=None)
    pub = key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
    key_id = hashlib.sha256(pub).digest()

    # package_gui_app.executable() emits the ABI v1 native startup record
    # and takes no ABI argument; the ZMET min_abi field carries the
    # manifest's ABI requirement instead.
    min_abi = int(zy.get("min_abi", 1))
    if min_abi < 1:
        raise SystemExit("zyrix.min_abi must be at least 1")
    image = executable(args.elf, args.stack)

    out = bytearray(b"ZMET1")
    out += struct.pack("<HH", 1, 0)

    def enc_id(s):
        b = s.encode()
        assert 0 < len(b) <= 22
        out.append(len(b))
        out.extend(b)

    enc_id(pkg_id)
    out += key_id
    out += struct.pack("<IIII", *version)
    out += bytes([1, 1])  # GuiApp, X86_64
    out += struct.pack("<I", min_abi)
    out += struct.pack("<I", int(zy.get("min_kernel", 0)))
    out += struct.pack("<I", 0)  # kernel_iface_max (0 = unbounded in core checks use min only if set)
    out += struct.pack("<I", caps)
    out.append(prio)
    deps = [parse_dependency(d) for d in zy.get("dependencies", [])]
    deps.sort(key=lambda d: d[0])
    out += struct.pack("<H", len(deps))
    for pid, opcode, ver in deps:
        enc_id(pid)
        out.append(opcode)
        out += struct.pack("<IIII", *ver)
        out.append(0)  # optional = false
    out += struct.pack("<H", 0)  # conflicts
    out += struct.pack("<H", 0)  # replaces
    out += bytes([1, 4])  # ScopeHint::SystemApp, min_fs_format 4
    out += hashlib.sha256(image).digest()
    lic = str(zy.get("license", "")).encode()
    assert len(lic) <= 64
    out += struct.pack("<H", len(lic))
    out += lic
    out.append(0)  # Channel::Stable
    out += struct.pack("<Q", 0)  # min_policy_epoch
    out += struct.pack("<I", zlib.crc32(bytes(out)) & 0xFFFFFFFF)
    args.out.write_bytes(bytes(out))
    print(f"{pkg_id}: wrote {len(out)}-byte ZMET to {args.out}")


if __name__ == "__main__":
    main()
