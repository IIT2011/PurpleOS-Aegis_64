#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
TARGET_DIR="${1:-$ROOT/../rust-std-aegis64}"
SYSROOT_SRC="$(rustc --print sysroot)/lib/rustlib/src/rust/library"

if [[ ! -d "$SYSROOT_SRC" ]]; then
    echo "Missing rust-src at $SYSROOT_SRC (install rust-src component)" >&2
    exit 1
fi

mkdir -p "$TARGET_DIR"
rm -rf "$TARGET_DIR/library"
cp -a "$SYSROOT_SRC" "$TARGET_DIR/library"
patch -d "$TARGET_DIR/library" -p5 < "$ROOT/sdk/rust_std_aegis64/rust-std-aegis64.patch"
echo "[OK] Applied x86_64-aegis64 Rust std PAL to $TARGET_DIR/library"
