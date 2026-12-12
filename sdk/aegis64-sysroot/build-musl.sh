#!/usr/bin/env bash
# Build a static musl libc for x86_64-aegis64.
#
# Aegis64 exposes a Linux-class x86-64 SYSCALL interface, so musl's x86_64
# syscall layer is reused without patching. The resulting headers and static
# archives are installed into sdk/aegis64-sysroot/sysroot, which the Gecko
# compiler wrappers consume through --sysroot=$AEGIS64_SYSROOT.
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
SRC_DIR=${MUSL_SRC_DIR:-$HERE/src}
BUILD_DIR=${MUSL_BUILD_DIR:-$HERE/build/musl}
SYSROOT=${AEGIS64_SYSROOT:-$HERE/sysroot}
MUSL_VERSION=${MUSL_VERSION:-1.2.5}
MUSL_SHA256=a9a118bbe84d8764da0ea0d28b3ab3fae8477fc7e4085d90102b8596fc7c75e4
TARBALL=$SRC_DIR/musl-$MUSL_VERSION.tar.gz
TREE=$SRC_DIR/musl-$MUSL_VERSION

TARGET_TRIPLE=${AEGIS64_CLANG_TARGET:-x86_64-unknown-linux-gnu}
CC_CMD=${MUSL_CC:-clang}
JOBS=${JOBS:-$(nproc 2>/dev/null || echo 2)}

mkdir -p "$SRC_DIR" "$BUILD_DIR" "$SYSROOT"

if [ ! -f "$TARBALL" ]; then
    echo "fetching musl $MUSL_VERSION"
    curl -fsSL "https://musl.libc.org/releases/musl-$MUSL_VERSION.tar.gz" -o "$TARBALL"
fi

echo "$MUSL_SHA256  $TARBALL" | sha256sum -c -

if [ ! -d "$TREE" ]; then
    tar xzf "$TARBALL" -C "$SRC_DIR"
fi

# crt1.o must stay non-PIC (Scrt1.o/rcrt1.o get -fPIC from the Makefile
# itself): a PIC crt1.o references _DYNAMIC and fails to link at the
# high (>= 2^39) base addresses Aegis64 APEXEC images require.
if ! grep -q 'obj/crt/crt1.o: CFLAGS_ALL' "$TREE/Makefile"; then
    printf '\nobj/crt/crt1.o: CFLAGS_ALL += -fno-pic -fno-pie\n' >>"$TREE/Makefile"
fi

cd "$BUILD_DIR"

# Static-only: Aegis64 has no dynamic loader, so libc.so/librt.so are out of
# scope. musl's own Makefile supplies -nostdinc/-ffreestanding, so the Android
# host headers are never consulted.
if [ ! -f config.mak ] || ! grep -q '^AR = llvm-ar' config.mak; then
    rm -f config.mak
    CC="$CC_CMD" \
    CFLAGS="-target $TARGET_TRIPLE -fPIC -fno-stack-protector -O2" \
    "$TREE/configure" \
        --target=x86_64-linux \
        --prefix=/ \
        --disable-shared \
        --enable-wrapper=no \
        AR=llvm-ar \
        RANLIB=llvm-ranlib \
        CROSS_COMPILE=
fi

rm -f obj/crt/crt1.o lib/crt1.o
make -j"$JOBS"
make install DESTDIR="$SYSROOT"

# musl does not ship Linux UAPI headers; install the small subset the C++
# runtimes (and later Gecko) include directly.
mkdir -p "$SYSROOT/include/linux"
cp -f "$HERE"/headers/linux/*.h "$SYSROOT/include/linux/"

# The linux-gnu clang driver searches $sysroot/usr/{include,lib} first.
# musl was installed flat (prefix=/), so mirror with symlinks.
mkdir -p "$SYSROOT/usr"
ln -sfn ../include "$SYSROOT/usr/include"
ln -sfn ../lib "$SYSROOT/usr/lib"

echo "musl installed under $SYSROOT"
find "$SYSROOT" -name 'libc.a' -o -name 'crt1.o' | sed 's/^/  /'
