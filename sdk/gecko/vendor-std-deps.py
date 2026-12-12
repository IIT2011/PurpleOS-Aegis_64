#!/usr/bin/env python3
"""Align Gecko's vendored crates with the Aegis64 rust std build.

Cargo builds Gecko's Rust crates and (via -Zbuild-std, patch 0010) the
Aegis64 std in one frozen resolution against Gecko's vendor directory
source. The std manifests require newer versions of some shared crates
than Gecko vendors, and some Gecko crates pin older majors than std
(object ^0.36 vs std ^0.39). Directory sources support multiple
versions via suffixed directories (object/, object-0.39.1/), so:

- crates whose newer version satisfies every Gecko ^-requirement are
  upgraded in place (cfg-if, libc, memchr, miniz_oxide, rustc-demangle,
  find-msvc-tools): vendor dir replaced, checksum regenerated, and the
  Cargo.lock entry updated;
- object/gimli keep Gecko's versions in the plain directory (their
  lock entries stay untouched) and gain suffixed directories with
  std's versions for cargo's build-std resolution;
- addr2line (std backtrace dep, not vendored by Gecko) is added as a
  plain vendor directory.

Idempotent.
"""
import hashlib
import json
import re
import subprocess
import sys
import tarfile
from pathlib import Path

UPGRADE_IN_PLACE = [
    "cfg-if",
    "libc",
    "memchr",
    "rustc-demangle",
]

# name -> Gecko's original version (plain dir + lock entry stay here)
MULTI = {
    "find-msvc-tools": "0.1.12",
    "gimli": "0.32.3",
    "miniz_oxide": "0.8.9",
    "object": "0.36.4",
    # std (rustc 1.100) uses rand 0.9 / rand_core 0.9; Gecko pins 0.8/0.6.
    "rand": "0.8.6",
    "rand_core": "0.6.4",
}

# std-only crates to add as plain vendor dirs. Frozen cargo resolution needs
# every crate in std's resolve graph present in the vendor source, even
# target-gated ones (wasip1/2/3, r-efi, ...) that are never compiled here.
ADD = [
    "addr2line",
    "dlmalloc",
    "fortanix-sgx-abi",
    "getopts",
    "hermit-abi",
    "moto-rt",
    "r-efi",
    "r-efi-alloc",
    "rand_xorshift",
    "rustc-literal-escaper",
    "unwinding",
    "vex-sdk",
    "wasip1",
    "wasip2",
    "wasip3",
    "wit-bindgen",
]

CRATE_CACHE = Path("/tmp/opencode/crates")


def lock_packages(path):
    text = path.read_text()
    pkgs = {}
    for block in re.split(r"\[\[package\]\]\n", text):
        m = re.match(r'name = "([^"]+)"\nversion = "([^"]+)"', block)
        if not m:
            continue
        cm = re.search(r'\nchecksum = "([^"]+)"', block)
        pkgs[m.group(1)] = (m.group(2), cm.group(1) if cm else None)
    return pkgs


def fetch_crate(name, version):
    crate = f"{name}-{version}.crate"
    for d in Path.home().glob(".cargo/registry/cache/*"):
        hit = d / crate
        if hit.exists():
            return hit
    out = CRATE_CACHE / crate
    out.parent.mkdir(parents=True, exist_ok=True)
    if not out.exists():
        url = f"https://static.crates.io/crates/{name}/{version}/download"
        subprocess.run(["curl", "-fsSL", "-o", str(out), url], check=True)
    return out


def install_vendor_dir(crate_dir, name, version, checksum):
    crate_file = fetch_crate(name, version)
    extract_dir = Path("/tmp/opencode/crates/extract")
    extract_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(crate_file, "r:gz") as tf:
        top = tf.getmembers()[0].name.split("/")[0]
        tf.extractall(extract_dir)
    src = extract_dir / top
    subprocess.run(["rm", "-rf", str(crate_dir)], check=True)
    crate_dir.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["cp", "-r", str(src), str(crate_dir)], check=True)
    subprocess.run(["rm", "-rf", str(extract_dir / top)], check=True)
    files = {}
    for f in sorted(crate_dir.rglob("*")):
        if f.is_file() and f.name != ".cargo-checksum.json":
            rel = f.relative_to(crate_dir).as_posix()
            files[rel] = hashlib.sha256(f.read_bytes()).hexdigest()
    payload = {"files": files}
    if checksum:
        payload["package"] = checksum
    (crate_dir / ".cargo-checksum.json").write_text(json.dumps(payload))
    return crate_file


def vendor_version(crate_dir):
    manifest = crate_dir / "Cargo.toml"
    if not manifest.exists():
        return None
    m = re.search(r'^version = "([^"]+)"', manifest.read_text(), re.M)
    return m.group(1) if m else None


def update_lock_entry(lock_text, name, version, checksum):
    pattern = re.compile(
        r'(name = "' + re.escape(name) + r'"\nversion = ")[^"]+(".*?checksum = ")[^"]+(")',
        re.S,
    )
    new_text, n = pattern.subn(
        lambda m: m.group(1) + version + m.group(2) + checksum + m.group(3),
        lock_text,
        count=1,
    )
    if n != 1:
        print(f"WARNING {name}: lock entry not updated", file=sys.stderr)
        return lock_text
    return new_text


def main():
    gecko = Path(sys.argv[1])
    std_root = Path(sys.argv[2])
    std_lock = lock_packages(std_root / "Cargo.lock")
    vendor = gecko / "third_party/rust"
    lock_path = gecko / "Cargo.lock"
    lock_text = lock_path.read_text()

    for name in UPGRADE_IN_PLACE:
        if name not in std_lock:
            continue
        version, checksum = std_lock[name]
        crate_dir = vendor / name
        if not crate_dir.exists():
            print(f"vendor-skip {name}: not vendored")
            continue
        if vendor_version(crate_dir) == version:
            print(f"vendor-ok {name} {version}")
            continue
        print(f"vendor-upgrade {name} -> {version}")
        install_vendor_dir(crate_dir, name, version, checksum)
        lock_text = update_lock_entry(lock_text, name, version, checksum)

    for name, gecko_version in MULTI.items():
        if name not in std_lock:
            continue
        std_version, std_checksum = std_lock[name]
        plain = vendor / name
        if vendor_version(plain) != gecko_version:
            print(f"vendor-restore {name} -> {gecko_version} (plain)")
            crate_file = install_vendor_dir(plain, name, gecko_version, None)
            gecko_checksum = hashlib.sha256(crate_file.read_bytes()).hexdigest()
            (plain / ".cargo-checksum.json").write_text(
                json.dumps(
                    {
                        "files": json.loads((plain / ".cargo-checksum.json").read_text())[
                            "files"
                        ],
                        "package": gecko_checksum,
                    }
                )
            )
            lock_text = update_lock_entry(lock_text, name, gecko_version, gecko_checksum)
        suffixed = vendor / f"{name}-{std_version}"
        if vendor_version(suffixed) == std_version:
            print(f"vendor-ok {name}-{std_version}")
        else:
            print(f"vendor-add {name}-{std_version}")
            install_vendor_dir(suffixed, name, std_version, std_checksum)

    for name in ADD:
        if name not in std_lock:
            continue
        version, checksum = std_lock[name]
        crate_dir = vendor / name
        if vendor_version(crate_dir) == version:
            print(f"vendor-ok {name} {version}")
        else:
            print(f"vendor-add {name} {version}")
            install_vendor_dir(crate_dir, name, version, checksum)

    lock_path.write_text(lock_text)
    print("vendor sync done")


if __name__ == "__main__":
    main()
