#!/usr/bin/env bash
set -euo pipefail

# Build script for Purple Files (.apapplication v2 / GUI ABI v1)
# Run from the Purple Files project directory or pass PURPLE_OS_ROOT=/path/to/OS

PURPLE_OS_ROOT="${PURPLE_OS_ROOT:-../..}"
LDSCRIPT="${LDSCRIPT:-$PURPLE_OS_ROOT/sdk/gui/purple_gui.ld}"
PACKER="${PACKER:-$PURPLE_OS_ROOT/scripts/package_gui_app.py}"
PUBLISHER_KEY="${PUBLISHER_KEY:-publisher.pem}"
OUT_DIR="${OUT_DIR:-out}"

mkdir -p "$OUT_DIR"

if [[ -f "$LDSCRIPT" ]]; then
    export RUSTFLAGS="-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 -C link-arg=-T$LDSCRIPT -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096"
else
    echo "Warning: linker script not found at $LDSCRIPT; set LDSCRIPT=/path/to/purple_gui.ld" >&2
fi

cargo build --release --target x86_64-unknown-none

ELF="target/x86_64-unknown-none/release/purple-files"
cp "$ELF" "$OUT_DIR/purple-files.elf"
echo "Built static ELF: $OUT_DIR/purple-files.elf"

if [[ -f "$PACKER" && -f "$PUBLISHER_KEY" ]]; then
    python3 "$PACKER" pack \
        "$OUT_DIR/purple-files.elf" \
        "$OUT_DIR/purple.files.apapplication" \
        --id purple.files \
        --name "Purple Files" \
        --version 1.0.0 \
        --author "Purple OS" \
        --description "Native file explorer with Live Aero glass" \
        --priority 2 \
        --shell \
        --width 800 \
        --height 520 \
        --stack 262144 \
        --resources "$PURPLE_OS_ROOT/assets/fonts/Inter/Inter-Regular.ttf" \
        --key "$PUBLISHER_KEY"
else
    echo "Skipping .apapplication packaging (set PACKER and PUBLISHER_KEY to package)."
fi
