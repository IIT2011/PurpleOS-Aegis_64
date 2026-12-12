#!/usr/bin/env bash
# Build Firefox/Gecko for x86_64-aegis64 using the generated mozconfig.
# Extra arguments are passed to `mach build` (e.g. -j4, or a target path).
set -uo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
gecko="${GECKO_SRC:-$root/gecko-src/firefox}"

"$root/sdk/gecko/apply-patches.sh" "$gecko"

# Align vendored crates shared with the Aegis64 std build (see script).
std_src="$(cd "$root/../rust-std-aegis64/library" 2>/dev/null && pwd || true)"
if [ -n "$std_src" ]; then
    python3 "$root/sdk/gecko/vendor-std-deps.py" "$gecko" "$std_src"
fi

mozconfig="$gecko/mozconfig.aegis64"
sed "s|@ROOT@|$root|g" "$root/sdk/gecko/mozconfig.aegis64.in" >"$mozconfig"

export MOZCONFIG="$mozconfig"
export RUST_TARGET_PATH="$root/sdk/gecko/target"
export AEGIS64_SYSROOT="${AEGIS64_SYSROOT:-$root/sdk/aegis64-sysroot/sysroot}"
export PATH="$root/sdk/gecko/toolchain:$PATH"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
# No installed std for x86_64-pc-aegis64: cargo builds it from this tree
# via -Zbuild-std (patch 0010), which needs bootstrap + the std source root.
export RUSTC_BOOTSTRAP=1
# Custom (non-builtin) target specs require unstable options in rustc.
export RUSTFLAGS="${RUSTFLAGS:-} -Zunstable-options"
std_root="$(cd "$root/../rust-std-aegis64/library" 2>/dev/null && pwd || echo "$root/../rust-std-aegis64/library")"
export __CARGO_TESTS_ONLY_SRC_ROOT="${__CARGO_TESTS_ONLY_SRC_ROOT:-$std_root}"

cd "$gecko"
./mach build "$@" 2>&1 | tee "$root/sdk/gecko/build.log"
exit "${PIPESTATUS[0]}"
