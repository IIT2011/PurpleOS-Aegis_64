#!/usr/bin/env bash
set -uo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
gecko="${GECKO_SRC:-$root/gecko-src/firefox}"

"$root/sdk/gecko/apply-patches.sh" "$gecko"

mozconfig="$gecko/mozconfig.aegis64"
sed "s|@ROOT@|$root|g" "$root/sdk/gecko/mozconfig.aegis64.in" >"$mozconfig"

export MOZCONFIG="$mozconfig"
export RUST_TARGET_PATH="$root/sdk/gecko/target"
export AEGIS64_SYSROOT="${AEGIS64_SYSROOT:-$root/sdk/aegis64-sysroot/sysroot}"
export PATH="$root/sdk/gecko/toolchain:$PATH"

cd "$gecko"
./mach configure "$@" 2>&1 | tee "$root/sdk/gecko/probe-configure.log"
exit "${PIPESTATUS[0]}"
