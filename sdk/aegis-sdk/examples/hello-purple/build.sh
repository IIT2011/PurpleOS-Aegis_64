#!/usr/bin/env bash
# Build the Hello Purple starter (freestanding ELF) from the monorepo.
# Packaging into a signed .apapplication additionally needs a publisher key
# and either the kernel tree's packer (PURPLE_OS_ROOT) or an APEXEC payload
# for `ap-pack pack`; see SDK/README.md.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
LDSCRIPT="${LDSCRIPT:-$ROOT/build/common/purple_gui.ld}"
OUT_DIR="${OUT_DIR:-$SCRIPT_DIR/out}"
mkdir -p "$OUT_DIR"

export RUSTFLAGS="-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 -C link-arg=-T$LDSCRIPT -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096"

cargo build --manifest-path "$ROOT/Cargo.toml" -p hello-purple --release --target x86_64-unknown-none

ELF="$ROOT/target/x86_64-unknown-none/release/hello-purple"
cp "$ELF" "$OUT_DIR/hello-purple.elf"
echo "Built static ELF: $OUT_DIR/hello-purple.elf"
echo "Next: pack with PURPLE_OS_ROOT=<kernel checkout> python3 \$PURPLE_OS_ROOT/scripts/package_gui_app.py pack, or convert to APEXEC and use ap-pack."
