#!/usr/bin/env python3
import argparse
import shutil
import subprocess
import tempfile
import time
import sys
from pathlib import Path

def main():
    parser = argparse.ArgumentParser(description="Run the POSIX guest suite through the UEFI disk boot path")
    parser.add_argument("--disk", type=Path, default=Path("build/ci-uefi.img"))
    parser.add_argument("--ovmf-code", type=Path)
    parser.add_argument("--ovmf-vars", type=Path)
    args = parser.parse_args()
    if not args.disk.is_file():
        parser.error("UEFI disk image must exist")

    code = args.ovmf_code
    vars_image = args.ovmf_vars
    if code is None or vars_image is None:
        pairs = [
            (Path("firmware/uefi/OVMF_CODE.4m.fd"), Path("firmware/uefi/OVMF_VARS.4m.fd")),
            (Path("/usr/share/OVMF/OVMF_CODE.fd"), Path("/usr/share/OVMF/OVMF_VARS.fd")),
            (Path("/usr/share/OVMF/OVMF_CODE_4M.fd"), Path("/usr/share/OVMF/OVMF_VARS_4M.fd")),
            (Path("/usr/share/OVMF/x64/OVMF_CODE.fd"), Path("/usr/share/OVMF/x64/OVMF_VARS.fd")),
            (Path("/usr/share/OVMF/x64/OVMF_CODE_4M.fd"), Path("/usr/share/OVMF/x64/OVMF_VARS_4M.fd")),
            (Path("/usr/share/edk2/x64/OVMF_CODE.fd"), Path("/usr/share/edk2/x64/OVMF_VARS.fd")),
            (Path("/usr/share/edk2/x64/OVMF_CODE.4m.fd"), Path("/usr/share/edk2/x64/OVMF_VARS.4m.fd")),
        ]
        found = next(((c, v) for c, v in pairs if c.is_file() and v.is_file()), None)
        if found is None:
            parser.error("could not locate a matching OVMF code/vars pair; pass --ovmf-code and --ovmf-vars")
        code = code or found[0]
        vars_image = vars_image or found[1]
    if not code.is_file() or not vars_image.is_file():
        parser.error("OVMF code and vars images must exist")

    print("=== Launching UEFI QEMU to Validate Aegis64 POSIX.1-2024 ===")
    temp = tempfile.TemporaryDirectory(prefix="purpleos-posix-")
    vars_copy = Path(temp.name) / "OVMF_VARS.fd"
    shutil.copyfile(vars_image, vars_copy)
    cmd = [
        "qemu-system-x86_64",
        "-machine", "q35",
        "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={code}",
        "-drive", f"if=pflash,unit=1,format=raw,file={vars_copy}",
        "-drive", f"file={args.disk},format=raw,index=0,media=disk",
        "-snapshot",
        "-serial", "stdio",
        "-display", "none",
        "-m", "256M",
        "-smp", "4",
        "-no-reboot",
    ]

    import threading
    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
        bufsize=0
    )

    captured_chunks = []
    def read_stdout():
        for ch in iter(lambda: proc.stdout.read(1), ''):
            captured_chunks.append(ch)
    t = threading.Thread(target=read_stdout, daemon=True)
    t.start()

    # Wait for the signed UEFI disk boot to reach the shell before sending input.
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        if "aegis64@purple:~$" in "".join(captured_chunks):
            break
        if proc.poll() is not None:
            break
        time.sleep(0.1)
    if "aegis64@purple:~$" not in "".join(captured_chunks):
        proc.terminate()
        proc.wait(timeout=5)
        t.join(timeout=2)
        print("=== UEFI boot failed before the AegisShell prompt ===")
        print("".join(captured_chunks))
        temp.cleanup()
        sys.exit(1)

    # Output-driven waits instead of fixed sleeps: the suite duration varies
    # with machine load, so wait for actual markers rather than guessing.
    def output_text():
        return "".join(captured_chunks)

    def send(command):
        for ch in command:
            proc.stdin.write(ch)
            proc.stdin.flush()
            time.sleep(0.01)

    def wait_for(predicate, timeout, what):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if predicate(output_text()):
                return True
            if proc.poll() is not None:
                break
            time.sleep(0.1)
        print(f"=== timed out waiting for {what} ===")
        return False

    send("posix status\n")
    wait_for(
        lambda text: "Aegis64 POSIX 2024 / IEEE Std 1003.1 Subsystem:" in text,
        60,
        "posix status output",
    )
    send("posix test\n")
    suite_done = wait_for(
        lambda text: "POSIX self-test sequence complete" in text,
        600,
        "POSIX self-test completion",
    )
    send("echo POSIX-SUITE-COMPLETED\n")
    if suite_done:
        # The typed command is echoed back, so require the shell's own
        # execution of it: a second occurrence after the echo.
        wait_for(
            lambda text: text.count("POSIX-SUITE-COMPLETED") >= 2,
            60,
            "echo round-trip",
        )

    proc.terminate()
    try:
        proc.wait(timeout=2)
    except subprocess.TimeoutExpired:
        proc.kill()

    stdout = "".join(captured_chunks)
    t.join(timeout=2)
    temp.cleanup()

    print("=== Captured Kernel & Shell POSIX Output ===")
    print(stdout)

    required_strings = [
        "Aegis64 POSIX 2024 / IEEE Std 1003.1 Subsystem:",
        "IEEE Std 1003.1-2024 / Linux x86_64 ABI Compatibility",
        "0xC0000080 / EFER.SCE Active (SYSCALL/SYSRET)",
        "FD 0 (stdin), FD 1 (stdout), FD 2 (stderr)",
        "Aegis64 POSIX.1-2024 Conformance & Hardening Suite",
        "[POSIX TEST 1/12] Standard Streams (stdin=0, stdout=1, stderr=2)... [POSIX OK]",
        "[POSIX TEST 2/12] File I/O Lifecycle (open, write, lseek, read, close)... [PASSED]",
        "[POSIX TEST 3/12] Shared Open-File Descriptions (dup / dup2 / shared offset)... [PASSED]",
        "[POSIX TEST 4/12] Metadata & File Status (sys_stat / sys_fstat)... [PASSED]",
        "[POSIX TEST 5/12] Virtual Memory Management (mmap / munmap / mprotect)... [PASSED]",
        "[POSIX TEST 6/12] Process Heap Expansion (sys_brk growth & contraction)... [PASSED]",
        "[POSIX TEST 7/12] Streaming Byte IPC (pipe / EOF / EPIPE detection)... [PASSED]",
        "[POSIX TEST 8/12] Real-Time & Monotonic Clocks (sys_clock_gettime)... [PASSED",
        "[POSIX TEST 9/12] Process Context & Signal Probing (getpid / kill)... [PASSED]",
        "[POSIX TEST 10/12] Signal Management (rt_sigaction / rt_sigprocmask)... [PASSED]",
        "[POSIX TEST 11/12] Directory & Path Operations (getcwd / chdir / access)... [PASSED]",
        "[POSIX TEST 12/12] User Memory Safety (rejection of null/kernel/unmapped)... [PASSED]",
        "POSIX self-test sequence complete; review each result above. fork and execve are implemented.",
        "POSIX-SUITE-COMPLETED"
    ]

    all_passed = True
    for s in required_strings:
        if s in stdout:
            print(f"[OK] Found expected output: '{s}'")
        else:
            print(f"[FAIL] Missing expected output: '{s}'")
            all_passed = False

    if all_passed:
        print("\n>>> ALL POSIX.1-2024 COMPLIANCE SUITE TESTS PASSED 100%! <<<")
        sys.exit(0)
    else:
        print("\n>>> POSIX COMPLIANCE SUITE FAILED! <<<")
        sys.exit(1)

if __name__ == "__main__":
    main()
