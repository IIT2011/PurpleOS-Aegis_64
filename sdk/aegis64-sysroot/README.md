# Aegis64 Sysroot (skeleton)

This directory is the staging point for the `x86_64-aegis64` C/C++ sysroot used
by the Gecko build. It is **not populated yet**; `sdk/gecko/toolchain` passes
`--sysroot=$AEGIS64_SYSROOT` only when that variable is set.

Planned layout:

```text
sdk/aegis64-sysroot/
  include/        musl public headers (+ generated bits/)
  include/c++/v1  libc++ headers
  lib/            libc.a, libm.a, libc++*.a, libc++abi.a, libunwind.a,
                  libclang_rt.builtins-x86_64.a
  lib/crt1.o      musl/CRT startup objects
```

The first target is a static-only sysroot. Dynamic loading, shared libraries,
locale data, and NSS modules are out of scope until the single-process browser
runs.

Build order:

1. musl `libc.a` with an `aegis64` arch variant over x86-64 syscalls.
2. `compiler-rt` builtins for `x86_64-unknown-linux-gnu` (or bare-metal).
3. `libunwind`, `libc++abi`, `libc++` in that order, static.
4. A C++17 smoke test (`sdk/gecko/probes/hello_cxx.cpp`) linked against the
   sysroot.
