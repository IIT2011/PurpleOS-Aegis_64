#!/usr/bin/env bash
# Build compiler-rt builtins + libunwind + libc++abi + libc++ (all static)
# for x86_64-unknown-linux-gnu against the musl sysroot produced by
# build-musl.sh, and install them into that sysroot.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
SRC_DIR=${LLVM_SRC_DIR:-$HERE/src}
BUILD_DIR=${LLVM_BUILD_DIR:-$HERE/build/runtimes}
SYSROOT=${AEGIS64_SYSROOT:-$HERE/sysroot}
LLVM_VERSION=${LLVM_VERSION:-21.1.8}
TARBALL=$SRC_DIR/llvm-project-$LLVM_VERSION.src.tar.xz
TREE=$SRC_DIR/llvm-project-$LLVM_VERSION.src
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 2)}

if [ ! -f "$SYSROOT/lib/libc.a" ]; then
    echo "error: musl sysroot missing at $SYSROOT; run build-musl.sh first" >&2
    exit 1
fi

if [ ! -d "$TREE" ]; then
    tar xJf "$TARBALL" -C "$SRC_DIR"
fi

export AEGIS64_SYSROOT="$SYSROOT"

# The host is Android/Termux: CMakeDetermineSystem reads
# $PREFIX/include/android/api-level.h for the HOST system version.
if [ -z "${PREFIX:-}" ] && [ -f /data/data/com.termux/files/usr/include/android/api-level.h ]; then
    export PREFIX=/data/data/com.termux/files/usr
fi

# Pre-seed GCC-style startup objects/names the linux-gnu clang driver asks
# for during CMake compiler/feature probes, before compiler-rt exists.
# Real builtins replace the libgcc stub after the build.
if [ ! -f "$SYSROOT/lib/crtbeginT.o" ]; then
    "$HERE/../gecko/toolchain/aegis64-clang" -nostdlib -ffreestanding -O2 \
        -c "$TREE/compiler-rt/lib/builtins/crtbegin.c" -o "$SYSROOT/lib/crtbeginT.o"
    cp -f "$SYSROOT/lib/crtbeginT.o" "$SYSROOT/lib/crtbeginS.o"
    "$HERE/../gecko/toolchain/aegis64-clang" -nostdlib -ffreestanding -O2 \
        -c "$TREE/compiler-rt/lib/builtins/crtend.c" -o "$SYSROOT/lib/crtend.o"
    cp -f "$SYSROOT/lib/crtend.o" "$SYSROOT/lib/crtendS.o"
    for stub in libgcc libgcc_s libgcc_eh; do
        if [ ! -f "$SYSROOT/lib/$stub.a" ]; then
            llvm-ar rcS "$SYSROOT/lib/$stub.a"
        fi
    done
fi

cmake -S "$TREE/runtimes" -B "$BUILD_DIR" -G Ninja \
    -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_SYSTEM_NAME=Linux \
    -DCMAKE_SYSTEM_PROCESSOR=x86_64 \
    -DCMAKE_SYSROOT="$SYSROOT" \
    -DCMAKE_C_COMPILER="$HERE/../gecko/toolchain/aegis64-clang" \
    -DCMAKE_CXX_COMPILER="$HERE/../gecko/toolchain/aegis64-clang++" \
    -DCMAKE_C_COMPILER_TARGET=x86_64-unknown-linux-gnu \
    -DCMAKE_CXX_COMPILER_TARGET=x86_64-unknown-linux-gnu \
    -DCMAKE_AR=$(command -v llvm-ar) \
    -DCMAKE_RANLIB=$(command -v llvm-ranlib) \
    -DCMAKE_NM=$(command -v llvm-nm) \
    -DCMAKE_INSTALL_PREFIX="$SYSROOT" \
    -DLLVM_ENABLE_ASSERTIONS=OFF \
    -DLLVM_ENABLE_RUNTIMES=compiler-rt\;libunwind\;libcxxabi\;libcxx \
    -DLLVM_DEFAULT_TARGET_TRIPLE=x86_64-unknown-linux-gnu \
    -DCOMPILER_RT_BUILD_BUILTINS=ON \
    -DCOMPILER_RT_BUILD_SANITIZERS=OFF \
    -DCOMPILER_RT_BUILD_LIBFUZZER=OFF \
    -DCOMPILER_RT_BUILD_PROFILE=OFF \
    -DCOMPILER_RT_BUILD_XRAY=OFF \
    -DCOMPILER_RT_BUILD_MEMPROF=OFF \
    -DCOMPILER_RT_BUILD_CTX_PROFILE=OFF \
    -DCOMPILER_RT_BUILD_ORC=OFF \
    -DCOMPILER_RT_BUILD_GWP_ASAN=OFF \
    -DCOMPILER_RT_DEFAULT_TARGET_TRIPLE=x86_64-unknown-linux-gnu \
    -DLIBUNWIND_ENABLE_SHARED=OFF \
    -DLIBUNWIND_ENABLE_STATIC=ON \
    -DLIBCXXABI_ENABLE_SHARED=OFF \
    -DLIBCXXABI_ENABLE_STATIC=ON \
    -DLIBCXX_ENABLE_SHARED=OFF \
    -DLIBCXX_ENABLE_ABI_LINKER_SCRIPT=OFF \
    -DLIBCXX_HAS_MUSL_LIBC=ON \
    -DLIBCXX_ENABLE_STATIC=ON \
    -DLIBCXX_ENABLE_EXPERIMENTAL_LIBRARY=OFF \
    -DLIBCXX_USE_COMPILER_RT=ON \
    -DLIBCXXABI_USE_COMPILER_RT=ON \
    -DLIBCXX_ENABLE_EXPERIMENTAL_LIBRARY=OFF \
    -DCOMPILER_RT_INCLUDE_TESTS=OFF \
    -DLIBUNWIND_INCLUDE_TESTS=OFF \
    -DLIBCXXABI_INCLUDE_TESTS=OFF \
    -DLIBCXX_INCLUDE_TESTS=OFF \
    -DLIBCXX_INCLUDE_BENCHMARKS=OFF \
    -DLLVM_OPTIMIZED_TABLEGEN=OFF

cmake --build "$BUILD_DIR" --parallel "$JOBS"
cmake --install "$BUILD_DIR"

# The linux-gnu clang driver expects GCC-style names in the sysroot library
# path. Provide aliases so plain `-lgcc` / `-lgcc_eh` / crtbeginT.o links work.
BUILTINS=$(find "$SYSROOT/lib" -name 'libclang_rt.builtins-x86_64.a' | head -n1 || true)
CRTbegin=$(find "$SYSROOT/lib" -name 'clang_rt.crtbegin-x86_64.o' | head -n1 || true)
CRTEND=$(find "$SYSROOT/lib" -name 'clang_rt.crtend-x86_64.o' | head -n1 || true)

if [ -n "$BUILTINS" ]; then
    cp -f "$BUILTINS" "$SYSROOT/lib/libgcc.a"
    echo "libgcc.a <= $BUILTINS"
else
    # The runtimes CMake build does not always generate builtins rules
    # (observed with the LLVM 21.1.8 runtimes meta-build: the phony
    # `builtins` target has no work). Compile the freestanding builtins
    # directly with the wrapper and archive them as libgcc.a.
    echo "cmake produced no libclang_rt.builtins; building libgcc.a manually"
    builtins_dir=$(mktemp -d)
    for src in "$TREE/compiler-rt/lib/builtins"/*.c \
               "$TREE/compiler-rt/lib/builtins/x86_64"/*.c; do
        [ -f "$src" ] || continue
        # crtbegin/crtend are startup objects, not builtins: including them
        # in libgcc.a duplicates __EH_FRAME_LIST_END__ etc. at link time.
        case "$src" in */crtbegin.c|*/crtend.c) continue ;; esac
        "$HERE/../gecko/toolchain/aegis64-clang" -O2 -ffreestanding -fno-builtin \
            -c "$src" -o "$builtins_dir/$(basename "${src%.c}").o"
    done
    for src in "$TREE/compiler-rt/lib/builtins/x86_64"/floatundis*.S; do
        [ -f "$src" ] || continue
        case "$src" in *chkstk*) continue ;; esac
        "$HERE/../gecko/toolchain/aegis64-clang" -O2 -ffreestanding \
            -c "$src" -o "$builtins_dir/$(basename "${src%.S}").o"
    done
    llvm-ar qc "$SYSROOT/lib/libgcc.a" "$builtins_dir"/*.o
    llvm-ranlib "$SYSROOT/lib/libgcc.a"
    rm -rf "$builtins_dir"
    echo "libgcc.a <= manual compiler-rt builtins"
fi
if [ -f "$SYSROOT/lib/libunwind.a" ]; then
    cp -f "$SYSROOT/lib/libunwind.a" "$SYSROOT/lib/libgcc_eh.a"
    cp -f "$SYSROOT/lib/libunwind.a" "$SYSROOT/lib/libgcc_s.a"
    echo "libgcc_eh.a/libgcc_s.a <= libunwind.a"
fi

# The host clang driver links libc++ as -lc++_shared even for the
# linux-gnu target. Provide that name as one merged static archive.
if [ -f "$SYSROOT/lib/libc++.a" ] && [ -f "$SYSROOT/lib/libc++abi.a" ]; then
    merged=$(mktemp -d)
    (cd "$merged" \
        && llvm-ar x "$SYSROOT/lib/libc++.a" \
        && llvm-ar x "$SYSROOT/lib/libc++abi.a" \
        && llvm-ar x "$SYSROOT/lib/libunwind.a" \
        && llvm-ar qc "$SYSROOT/lib/libc++_shared.a" ./*.o \
        && llvm-ranlib "$SYSROOT/lib/libc++_shared.a")
    rm -rf "$merged"
    cp -f "$SYSROOT/lib/libc++_shared.a" "$SYSROOT/lib/libstdc++.a"
    # Linux clang >= 19 links static libc++ with only `-lc++` and does not
    # add `-lc++abi`; fold the ABI and unwinder into libc++.a as well so a
    # plain `-lc++` resolves operator new/delete, __cxa_*, and _Unwind_*.
    cp -f "$SYSROOT/lib/libc++_shared.a" "$SYSROOT/lib/libc++.a"
    echo "libc++_shared.a/libstdc++.a/libc++.a <= merged libc+++libc++abi+libunwind"
fi
if [ -n "$CRTbegin" ]; then
    cp -f "$CRTbegin" "$SYSROOT/lib/crtbeginT.o"
    cp -f "$CRTbegin" "$SYSROOT/lib/crtbeginS.o"
    echo "crtbeginT/S.o <= $CRTbegin"
fi
if [ -n "$CRTEND" ]; then
    cp -f "$CRTEND" "$SYSROOT/lib/crtend.o"
    echo "crtend.o <= $CRTEND"
fi

# GCC-style directory layout for --gcc-toolchain: on hosts with a native
# GCC install, clang otherwise searches the host GCC directories (and picks
# up the host libgcc_s.so script) ahead of this sysroot. The toolchain
# wrappers pass --gcc-toolchain=$SYSROOT when this directory exists, which
# makes the driver use only the objects linked here.
gcc_ver_dir="$SYSROOT/lib/gcc/x86_64-unknown-linux-gnu/16"
mkdir -p "$gcc_ver_dir"
for f in crtbeginT.o crtend.o libgcc.a libgcc_eh.a libgcc_s.a; do
    if [ -f "$SYSROOT/lib/$f" ]; then
        ln -sfn "../../$f" "$gcc_ver_dir/$f"
    fi
done
echo "gcc-toolchain layout under $gcc_ver_dir"

echo "runtimes installed under $SYSROOT"
ls -l "$SYSROOT/lib/libc++".a "$SYSROOT/lib/libc++abi.a" "$SYSROOT/lib/libunwind.a" "$SYSROOT/lib/libgcc.a" 2>/dev/null | sed 's/^/  /'
find "$SYSROOT/include" -maxdepth 3 -path '*c++/v1/vector' | sed 's/^/  /'
