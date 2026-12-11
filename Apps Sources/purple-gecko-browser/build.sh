#!/usr/bin/env bash
set -euo pipefail

PURPLE_OS_ROOT="$(cd "${PURPLE_OS_ROOT:-../..}" && pwd)"
RUST_STD_ROOT="$(cd "${RUST_STD_ROOT:-$PURPLE_OS_ROOT/../rust-std-aegis64/library}" && pwd)"
TARGET_JSON="$PURPLE_OS_ROOT/x86_64-aegis64.json"
LDSCRIPT="${LDSCRIPT:-$PURPLE_OS_ROOT/sdk/gui/purple_gui.ld}"
PACKER="${PACKER:-$PURPLE_OS_ROOT/scripts/package_gui_app.py}"
PUBLISHER_KEY="${PUBLISHER_KEY:-$HOME/.purpleos-keys/gecko_publisher.pem}"
OUT_DIR="${OUT_DIR:-build}"

mkdir -p "$OUT_DIR"

export RUSTFLAGS="--cap-lints warn -C link-arg=-T$LDSCRIPT -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096"
export __CARGO_TESTS_ONLY_SRC_ROOT="$RUST_STD_ROOT"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export RUSTC_BOOTSTRAP=1

cargo build --release --target "$TARGET_JSON" -Zbuild-std=std,panic_abort -Zjson-target-spec

ELF="target/x86_64-aegis64/release/purple-gecko-browser"
cp "$ELF" "$OUT_DIR/purple-gecko-browser.elf"
echo "Built static ELF: $OUT_DIR/purple-gecko-browser.elf"

python3 "$PACKER" pack \
    "$OUT_DIR/purple-gecko-browser.elf" \
    "$OUT_DIR/purple.gecko.apapplication" \
    --id purple.gecko \
    --name "Purple Gecko" \
    --version 0.2.0 \
    --author "Purple OS" \
    --description "Gecko/Firefox-component Pure-Rust browser for Purple OS" \
    --priority 2 \
    --width 920 \
    --height 580 \
    --stack 262144 \
    --resources "$PURPLE_OS_ROOT/assets/fonts/Inter/Inter-Regular.ttf" \
    --key "$PUBLISHER_KEY"
