#!/usr/bin/env bash
# Driver template build — two clearly separated stages:
#   1. Compile the Rust entrypoint source for x86_64-unknown-none (proves
#      the source builds; produces an rlib, NOT an .apdrv).
#   2. OPTIONAL fixture packaging with the kernel builder (hand-assembled
#      demo entrypoints, UNSIGNED unless --signing-key is supplied to it).
#      Stage 2 does not consume stage 1 output — see README "Known limitations".
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export RUSTFLAGS="-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096"
cargo build --manifest-path "$DIR/Cargo.toml" --release --target x86_64-unknown-none
echo "Stage 1 OK: Rust driver source compiles (rlib under target/)."

if [[ -n "${PURPLE_OS_ROOT:-}" && -f "$PURPLE_OS_ROOT/scripts/build_apdrv.py" ]]; then
    OUT="$DIR/out"; mkdir -p "$OUT"
    echo "Stage 2 (fixture packaging via kernel builder; unsigned unless a signing key is configured there):"
    python3 "$PURPLE_OS_ROOT/scripts/build_apdrv.py" "$OUT" 2>&1 | tail -3 || true
    if [[ -x "$(command -v aegis || true)" ]]; then
        aegis inspect "$OUT"/*.apdrv 2>/dev/null | head -20 || true
    fi
    echo "NOTE: fixture .apdrv files are unsigned/inspection-only and the kernel will reject them without a Creator RSA signature."
else
    echo "Stage 2 skipped: set PURPLE_OS_ROOT to a PurpleOS-Aegis_64 checkout for fixture packaging."
fi
