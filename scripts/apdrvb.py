#!/usr/bin/env python3
"""APDRVB category driver bundle builder/verifier/inspector.

Bundle = signed .apdrvb container holding complete .apdrv members
(each retains its own signature). See docs/APDRVB_FORMAT_SPECIFICATION.md.
"""

import argparse
import os
import struct
import subprocess
import sys
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from apdrvb_registry import category_id, is_known  # noqa: E402

MAGIC = b"APDRVB01"
VERSION = 1
HEADER_FMT = "<8sIIIIIIIIII"  # magic, version, hdr_size, cat_id, count,
#                               manifest_off, manifest_size, total_size,
#                               flags, crc32, reserved  -> 48 bytes
HEADER_SIZE = struct.calcsize(HEADER_FMT)
ENTRY_FMT = "<32sIIIIII"  # name, offset, size, crc32, packed_vd, abi_major, reserved
ENTRY_SIZE = struct.calcsize(ENTRY_FMT)
ALIGN = 8

MAX_BUNDLE_SIZE = 512 * 1024 * 1024
MAX_MANIFEST_SIZE = 256 * 1024
MAX_MEMBERS = 256
MAX_MEMBER_SIZE = 64 * 1024 * 1024
SIG_HEX_SIZE = 512

APDRV_HDR_FMT = "<8sII8s32s64s32s" + "I" * 18 + "HHIII"
APDRV_HDR_SIZE = struct.calcsize(APDRV_HDR_FMT)  # 240


def _align(n):
    return (n + ALIGN - 1) // ALIGN * ALIGN


def sign_payload(payload, key, passin_env):
    cmd = ["openssl", "dgst", "-sha256", "-sign", key]
    if passin_env:
        cmd += ["-passin", f"env:{passin_env}"]
    env = os.environ.copy()
    r = subprocess.run(cmd, input=payload, stdout=subprocess.PIPE,
                       stderr=subprocess.PIPE, check=True, env=env)
    if len(r.stdout) != 256:
        raise SystemExit("error: signing key must produce an RSA-2048 signature")
    return r.stdout.hex().encode("ascii")


def member_info(data):
    """Validate minimal APDRV header; return (name, vendor, device, abi_major)."""
    if len(data) < APDRV_HDR_SIZE + SIG_HEX_SIZE:
        raise SystemExit("error: member smaller than header+signature")
    f = struct.unpack_from(APDRV_HDR_FMT, data, 0)
    if f[0] != b"APDRV100" or f[3] != b"AEGISMOD":
        raise SystemExit("error: member is not an APDRV100/AEGISMOD image")
    name = f[4].split(b"\0")[0].decode("utf-8", "replace")
    vendor, device = f[25], f[26]
    abi_major = f[29] & 0xFFFF
    return name, vendor, device, abi_major


def pack(category, member_paths, out_path, signing_key=None, passin_env="AEGIS_CREATOR_KEY_PASSPHRASE"):
    cat_id = category_id(category)
    members = []
    seen = set()
    for path in member_paths:
        data = open(path, "rb").read()
        if len(data) > MAX_MEMBER_SIZE:
            raise SystemExit(f"error: member {path} exceeds MAX_MEMBER_SIZE")
        name, vendor, device, abi = member_info(data)
        if name in seen:
            raise SystemExit(f"error: duplicate member name {name!r}")
        seen.add(name)
        members.append((name, data, vendor, device, abi))
    if len(members) > MAX_MEMBERS:
        raise SystemExit("error: member count exceeds MAX_MEMBERS")

    manifest_off = HEADER_SIZE
    manifest_size = len(members) * ENTRY_SIZE
    if manifest_size > MAX_MANIFEST_SIZE:
        raise SystemExit("error: manifest exceeds MAX_MANIFEST_SIZE")
    offsets = []
    cursor = _align(manifest_off + manifest_size)
    for _name, data, _v, _d, _a in members:
        offsets.append(cursor)
        cursor = _align(cursor + len(data))
    total_size = cursor
    if total_size > MAX_BUNDLE_SIZE:
        raise SystemExit("error: bundle exceeds MAX_BUNDLE_SIZE")

    manifest = bytearray()
    for (name, data, vendor, device, abi), off in zip(members, offsets):
        packed_vd = (vendor << 16) | device
        manifest += struct.pack(
            ENTRY_FMT,
            name.encode("ascii")[:32].ljust(32, b"\0"),
            off, len(data), zlib.crc32(data) & 0xFFFFFFFF,
            packed_vd, abi, 0,
        )

    header = struct.pack(
        HEADER_FMT, MAGIC, VERSION, HEADER_SIZE, cat_id, len(members),
        manifest_off, manifest_size, total_size, 0x1, 0, 0,
    )
    body = bytearray(header + bytes(manifest))
    for (_n, data, _v, _d, _a), off in zip(members, offsets):
        body += b"\0" * (off - len(body))
        body += data
    body += b"\0" * (total_size - len(body))
    crc = zlib.crc32(bytes(body)) & 0xFFFFFFFF
    struct.pack_into("<I", body, 40, crc)  # crc32 field (zeroed above)

    full = bytes(body)
    if signing_key:
        full += sign_payload(full, signing_key, passin_env)
    out = open(out_path, "wb")
    out.write(full)
    out.close()
    names = ", ".join(n for n, *_ in members) or "(empty)"
    print(f"[OK] {out_path} ({len(full)} bytes) category={category}({cat_id}) "
          f"members={len(members)} [{names}] signed={bool(signing_key)}")
    return out_path


def parse_bundle(data):
    """Structural parse mirroring kernel checks. Returns (header, entries)."""
    if len(data) < HEADER_SIZE:
        raise ValueError("bundle smaller than header")
    (magic, version, hdr_size, cat_id, count, man_off, man_size,
     total, flags, crc, _res) = struct.unpack_from(HEADER_FMT, data, 0)
    if magic != MAGIC:
        raise ValueError("bad magic (not APDRVB01)")
    if version != VERSION:
        raise ValueError(f"unsupported bundle version {version}")
    if hdr_size != HEADER_SIZE:
        raise ValueError("bad header size")
    if total > MAX_BUNDLE_SIZE:
        raise ValueError("bundle exceeds MAX_BUNDLE_SIZE")
    if man_size > MAX_MANIFEST_SIZE:
        raise ValueError("manifest exceeds MAX_MANIFEST_SIZE")
    if count > MAX_MEMBERS:
        raise ValueError("member count exceeds MAX_MEMBERS")
    if total > len(data):
        raise ValueError("bundle truncated (total_size beyond file)")
    if man_off < HEADER_SIZE or man_off + man_size > total:
        raise ValueError("manifest out of bounds")
    if man_size != count * ENTRY_SIZE:
        raise ValueError("manifest size != member_count * entry_size")
    entries = []
    seen = set()
    for i in range(count):
        name_b, off, size, mcrc, packed_vd, abi, _r = struct.unpack_from(
            ENTRY_FMT, data, man_off + i * ENTRY_SIZE)
        name = name_b.split(b"\0")[0].decode("utf-8", "replace")
        if not name or name in seen:
            raise ValueError(f"duplicate/invalid member name {name!r}")
        seen.add(name)
        if size > MAX_MEMBER_SIZE or off + size > total or off < man_off + man_size:
            raise ValueError(f"member {name!r} out of bounds")
        entries.append({
            "name": name, "offset": off, "size": size, "crc32": mcrc,
            "vendor": packed_vd >> 16, "device": packed_vd & 0xFFFF, "abi": abi,
        })
    # overlap: members must not overlap each other or header/manifest
    spans = sorted((e["offset"], e["offset"] + e["size"]) for e in entries)
    for (s1, e1), (s2, _e2) in zip(spans, spans[1:]):
        if s2 < e1:
            raise ValueError("overlapping member regions")
    expected_crc = zlib.crc32(data[:40] + b"\0\0\0\0" + data[44:total]) & 0xFFFFFFFF
    crc_ok = (expected_crc == crc)
    hdr = {
        "category_id": cat_id, "member_count": count, "total_size": total,
        "flags": flags, "crc32": crc, "crc_ok": crc_ok,
        "known_category": is_known(cat_id),
    }
    return hdr, entries


def verify(path, pubkey=None, passin_env="AEGIS_CREATOR_KEY_PASSPHRASE"):
    data = open(path, "rb").read()
    total = struct.unpack_from("<I", data, 32)[0] if len(data) >= 36 else 0
    signed = len(data) >= total + SIG_HEX_SIZE
    payload = data[:total]
    sig_hex = data[total:total + SIG_HEX_SIZE] if signed else b""
    sig_ok = None
    if pubkey and signed:
        import tempfile
        with tempfile.NamedTemporaryFile(delete=False) as sf:
            sf.write(bytes.fromhex(sig_hex.decode("ascii")))
            sig_file = sf.name
        try:
            r = subprocess.run(
                ["openssl", "dgst", "-sha256", "-verify", pubkey,
                 "-signature", sig_file],
                input=payload, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            sig_ok = (r.returncode == 0)
        finally:
            os.unlink(sig_file)
    hdr, entries = parse_bundle(data)
    print(f"{path}: category_id={hdr['category_id']} known={hdr['known_category']} "
          f"members={hdr['member_count']} crc_ok={hdr['crc_ok']} "
          f"sig_ok={sig_ok if sig_ok is not None else '(no key given)'}")
    for e in entries:
        mdata = data[e["offset"]:e["offset"] + e["size"]]
        mcrc_ok = (zlib.crc32(mdata) & 0xFFFFFFFF) == e["crc32"]
        print(f"  {e['name']}: vendor={e['vendor']:04x} device={e['device']:04x} "
              f"abi={e['abi']} size={e['size']} crc_ok={mcrc_ok}")
    return hdr, entries, sig_ok


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("pack")
    p.add_argument("--category", required=True, help="registry category ID, e.g. NETWORK")
    p.add_argument("--out", required=True)
    p.add_argument("--signing-key")
    p.add_argument("--passin-env", default="AEGIS_CREATOR_KEY_PASSPHRASE")
    p.add_argument("members", nargs="*")
    v = sub.add_parser("verify")
    v.add_argument("bundle")
    v.add_argument("--pubkey")
    v.add_argument("--passin-env", default="AEGIS_CREATOR_KEY_PASSPHRASE")
    i = sub.add_parser("inspect")
    i.add_argument("bundle")
    args = ap.parse_args()

    if args.cmd == "pack":
        pack(args.category, args.members, args.out, args.signing_key, args.passin_env)
    elif args.cmd == "verify":
        hdr, _e, sig_ok = verify(args.bundle, args.pubkey, args.passin_env)
        if not hdr["crc_ok"] or sig_ok is False or (args.pubkey and sig_ok is not True):
            sys.exit("verify: FAIL")
        print("verify: OK (structural" + (", signature verified)" if sig_ok else ", signature not checked)"))
    else:
        hdr, entries = parse_bundle(open(args.bundle, "rb").read())
        print(f"category_id={hdr['category_id']} known={hdr['known_category']} "
              f"members={hdr['member_count']} total={hdr['total_size']} crc_ok={hdr['crc_ok']}")
        for e in entries:
            print(f"  {e['name']}: off={e['offset']} size={e['size']} "
                  f"vendor={e['vendor']:04x} device={e['device']:04x} abi={e['abi']}")


if __name__ == "__main__":
    main()
