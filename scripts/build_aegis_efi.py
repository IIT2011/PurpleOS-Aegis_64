#!/usr/bin/env python3
"""Build the AegisX64 loader and sign the kernel for PurpleFS staging."""

import argparse
import getpass
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from sign_cmddb import sign_payload_rsa
from kernel_signing import SIGNATURE_DOMAIN, creator_modulus, kernel_entry_address, valid_creator_signature


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, default=Path("target/x86_64-unknown-none/debug/aegis64"))
    parser.add_argument("--build-kernel", action="store_true",
                        help="rebuild the debug kernel from current sources before signing it")
    parser.add_argument("--kernel-feature", action="append", default=[],
                        help="Cargo feature for --build-kernel; may be repeated")
    parser.add_argument("--output", type=Path, default=Path("target/Aegisx64.efi"))
    parser.add_argument("--signature-output", type=Path, default=Path("target/kernel.sig"),
                        help="output for the 8-byte entry address and 256-byte kernel signature")
    toolchain = parser.add_mutually_exclusive_group()
    toolchain.add_argument("--sysroot", type=Path, help="alternate sysroot containing the Rust UEFI target")
    toolchain.add_argument("--build-std", action="store_true",
                           help="build target core from rust-src with Cargo -Z build-std")
    parser.add_argument("--development", action="store_true", help="allow Secure Boot to be off")
    signing = parser.add_mutually_exclusive_group(required=True)
    signing.add_argument("--signing-key", type=Path, help="offline Creator RSA private key")
    signing.add_argument("--kernel-signature", type=Path,
                         help="detached 256-byte signature or 264-byte kernel.sig metadata")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    if not args.kernel.is_absolute():
        args.kernel = root / args.kernel
    if not args.output.is_absolute():
        args.output = root / args.output
    if not args.signature_output.is_absolute():
        args.signature_output = root / args.signature_output
    if args.kernel_signature and not args.kernel_signature.is_absolute():
        args.kernel_signature = root / args.kernel_signature
    if args.signing_key and not args.signing_key.is_absolute():
        args.signing_key = root / args.signing_key
    if args.build_kernel and args.kernel.resolve() != (root / "target/x86_64-unknown-none/debug/aegis64").resolve():
        parser.error("--build-kernel builds only the workspace debug kernel; use its default --kernel path")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    source = root / "boot/uefi/main.rs"
    modulus = creator_modulus(root)
    if args.build_kernel:
        command = ["cargo", "build", "--locked", "--target", "x86_64-unknown-none"]
        if args.kernel_feature:
            command += ["--features", ",".join(args.kernel_feature)]
        kernel_env = os.environ.copy()
        # The repository's Termux toolchain config uses Cargo build-std.
        kernel_env.setdefault("RUSTC_BOOTSTRAP", "1")
        subprocess.run(command, cwd=root, env=kernel_env, check=True)
    with TemporaryDirectory(dir=args.output.parent) as temp:
        kernel_bytes = args.kernel.read_bytes()
        kernel = Path(temp, "kernel.elf")
        kernel.write_bytes(kernel_bytes)
        try:
            entry_bytes = kernel_entry_address(kernel)
        except (OSError, RuntimeError, ValueError) as exc:
            parser.error(str(exc))
        payload = SIGNATURE_DOMAIN + entry_bytes + kernel_bytes
        if args.signing_key:
            try:
                key_path = args.signing_key.resolve()
                pass_file = key_path.parent / "creator_key.txt"
                if not os.environ.get("AEGIS_CREATOR_KEY_PASSPHRASE") and not pass_file.is_file():
                    openssl = shutil.which("openssl")
                    if not openssl:
                        parser.error("OpenSSL is required to sign the kernel")
                    probe = subprocess.run([openssl, "pkey", "-in", str(key_path), "-passin",
                                            "pass:", "-noout"],
                                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                           stderr=subprocess.DEVNULL)
                    if probe.returncode != 0:
                        passphrase = getpass.getpass("Creator private key passphrase: ")
                        os.environ["AEGIS_CREATOR_KEY_PASSPHRASE"] = passphrase
                        check = subprocess.run([openssl, "pkey", "-in", str(key_path), "-passin",
                                                "env:AEGIS_CREATOR_KEY_PASSPHRASE", "-noout"],
                                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                               stderr=subprocess.DEVNULL)
                        if check.returncode != 0:
                            os.environ.pop("AEGIS_CREATOR_KEY_PASSPHRASE", None)
                            parser.error("could not unlock the Creator private key; check the passphrase")
                try:
                    signature = bytes.fromhex(sign_payload_rsa(payload, str(key_path)))
                finally:
                    os.environ.pop("AEGIS_CREATOR_KEY_PASSPHRASE", None)
            except (OSError, RuntimeError) as exc:
                parser.error(f"could not sign this kernel: {exc}")
        else:
            supplied = args.kernel_signature.read_bytes()
            if len(supplied) == 264:
                if supplied[:8] != entry_bytes:
                    parser.error("the supplied signature metadata belongs to a different kernel entry point; rebuild and sign the current kernel")
                signature = supplied[8:]
            elif len(supplied) == 256:
                signature = supplied
            else:
                parser.error("--kernel-signature must be a 256-byte detached signature or 264-byte kernel.sig metadata file")
        if not valid_creator_signature(modulus, payload, signature):
            parser.error("kernel signature does not match this exact kernel and the configured Creator public key; rebuild, then sign the resulting kernel")
        env = os.environ.copy()
        env.pop("AEGIS_ALLOW_INSECURE_UEFI", None)
        if args.development:
            env["AEGIS_ALLOW_INSECURE_UEFI"] = "1"
        output = Path(temp, "Aegisx64.efi")
        target = "x86_64-unknown-uefi"
        if args.build_std:
            manifest = Path(temp, "Cargo.toml").resolve()
            manifest.write_text(
                '[package]\nname = "aegisx64"\nversion = "0.0.0"\nedition = "2021"\n'
                f'[[bin]]\nname = "Aegisx64"\npath = {json.dumps(source.as_posix())}\n'
                '[profile.release]\npanic = "abort"\nopt-level = 2\n',
                encoding="utf-8",
            )
            build_dir = Path(temp, "cargo-target").resolve()
            command = ["cargo", "build", "--release", "-Z", "build-std=core",
                       "--manifest-path", str(manifest), "--target", target,
                       "--target-dir", str(build_dir)]
            output = build_dir / target / "release/Aegisx64.efi"
        else:
            command = ["rustc", "--edition=2021", "--target", target, "-C", "panic=abort",
                       "-C", "opt-level=2", "-o", str(output), str(source)]
            if args.sysroot:
                command += ["--sysroot", str(args.sysroot)]
        subprocess.run(command, env=env, check=True)
        args.signature_output.parent.mkdir(parents=True, exist_ok=True)
        args.signature_output.write_bytes(entry_bytes + signature)
        output.replace(args.output)


if __name__ == "__main__":
    main()
