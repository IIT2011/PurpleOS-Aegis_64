#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
PURPLE_OS_ROOT="${PURPLE_OS_ROOT:-../..}"
LDSCRIPT="${LDSCRIPT:-$PURPLE_OS_ROOT/sdk/gui/purple_gui.ld}"
PACKER="${PACKER:-$PURPLE_OS_ROOT/scripts/package_gui_app.py}"
OUT_DIR="${OUT_DIR:-build}"
target_dir="${CARGO_TARGET_DIR:-target}"
target="x86_64-unknown-none"

mkdir -p "$OUT_DIR"
if [[ -z "${RUSTFLAGS:-}" && -z "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    flags=(-C relocation-model=static -C code-model=large
           -C target-feature=-avx,-avx2 -C "link-arg=-T$LDSCRIPT")
    CARGO_ENCODED_RUSTFLAGS="$(IFS=$'\x1f'; printf '%s' "${flags[*]}")"
    export CARGO_ENCODED_RUSTFLAGS
fi

CARGO_TARGET_DIR="$target_dir" cargo build --locked --release --target "$target" -p vlc-app
elf="$OUT_DIR/vlc.elf"
cp -- "$target_dir/$target/release/vlc" "$elf"
echo "Built $elf"

if [[ -n "${PUBLISHER_KEY:-}" ]]; then
    python3 "$PACKER" pack "$elf" "$OUT_DIR/vlc.apapplication" \
        --id vlc --name "VLC Media Player" --version 3.0.21 \
        --author "VideoLAN / PurpleOS" --description "PurpleOS media player" \
        --width 854 --height 480 --priority 2 --key "$PUBLISHER_KEY"
fi
