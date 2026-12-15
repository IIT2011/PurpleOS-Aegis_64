#!/usr/bin/env bash
# Build this template project for Purple OS (x86_64-unknown-none).
# Equivalent: `aegis build --app .` from an SDK checkout.
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export RUSTFLAGS="-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 -C link-arg=-T$DIR/purple_gui.ld -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096"
cargo build --manifest-path "$DIR/Cargo.toml" --release --target x86_64-unknown-none
echo "Built ELF under $DIR/target/x86_64-unknown-none/release/"
