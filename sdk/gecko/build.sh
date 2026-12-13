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

# Termux/proot hosts: clang resolves to Termux's Android/bionic
# clang, but rustc's host std is linux-gnu/glibc — host links
# through bionic clang produce binaries bionic's loader rejects
# (PT_TLS alignment 8 < 64) or that need bionic sonames. The glibc
# cc/c++ in the same rootfs link consistent host binaries. Append
# to the generated mozconfig (mach only honors top-level mozconfig
# exports for HOST_CC; shell conditionals there are ignored).
case "$(cc -dumpmachine 2>/dev/null)" in
    *aarch64*linux-gnu*)
        printf 'export HOST_CC=cc\nexport HOST_CXX=c++\nexport LIBCLANG_PATH=/usr/lib\nac_add_options --with-libclang-path=/usr/lib\n' >>"$mozconfig"
        export HOST_CC="${HOST_CC:-cc}"
        export HOST_CXX="${HOST_CXX:-c++}"
        # glibc libclang for bindgen build scripts (Termux's bionic
        # libclang.so cannot dlopen into glibc-linked host binaries).
        export LIBCLANG_PATH="${LIBCLANG_PATH:-/usr/lib}"
        ;;
esac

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
