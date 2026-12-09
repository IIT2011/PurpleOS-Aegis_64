"""Shared signing and verification helpers for the UEFI kernel handoff."""

import hashlib
import re
import struct
import subprocess
import shutil
from pathlib import Path


SIGNATURE_DOMAIN = b"PurpleOS/UEFI-KERNEL/v1\0"
SIGNATURE_SIZE = 256
METADATA_SIZE = 8 + SIGNATURE_SIZE


def creator_modulus(repo_root):
    trust_anchor = (Path(repo_root) / "src/crypto/creator.rs").read_text(encoding="ascii")
    modulus_bytes = bytes(int(word, 16) for word in re.findall(r"0x([0-9a-f]{2})\b", trust_anchor))
    if len(modulus_bytes) != SIGNATURE_SIZE:
        raise ValueError("Creator trust anchor must contain a 2048-bit RSA modulus")
    return int.from_bytes(modulus_bytes, "big")


def kernel_entry_address(kernel_path):
    nm = shutil.which("rust-nm") or shutil.which("llvm-nm") or shutil.which("nm")
    if not nm:
        raise RuntimeError("Could not find rust-nm, llvm-nm, or nm to locate aegis_uefi_entry")
    symbols = subprocess.check_output([nm, "--defined-only", str(kernel_path)], text=True)
    entries = [line.split()[0] for line in symbols.splitlines() if line.endswith(" T aegis_uefi_entry")]
    if len(entries) != 1:
        raise ValueError("the kernel must contain exactly one aegis_uefi_entry symbol")
    return struct.pack("<Q", int(entries[0], 16))


def valid_creator_signature(modulus, payload, signature):
    digest_info = bytes.fromhex("3031300d060960864801650304020105000420") + hashlib.sha256(payload).digest()
    expected = b"\x00\x01" + b"\xff" * (SIGNATURE_SIZE - len(digest_info) - 3) + b"\x00" + digest_info
    value = int.from_bytes(signature, "big")
    return (modulus.bit_length() == 2048 and len(signature) == SIGNATURE_SIZE and value < modulus
            and pow(value, 65537, modulus).to_bytes(SIGNATURE_SIZE, "big") == expected)


def verify_kernel_metadata(repo_root, kernel_path, kernel_bytes, metadata):
    if len(metadata) != METADATA_SIZE:
        raise ValueError(f"kernel signature metadata must be {METADATA_SIZE} bytes (entry address + RSA signature)")
    expected_entry = kernel_entry_address(kernel_path)
    if metadata[:8] != expected_entry:
        raise ValueError("kernel signature metadata is stale: its entry address does not match this kernel")
    payload = SIGNATURE_DOMAIN + expected_entry + kernel_bytes
    if not valid_creator_signature(creator_modulus(repo_root), payload, metadata[8:]):
        raise ValueError("kernel signature does not match this kernel and the configured Creator public key")
