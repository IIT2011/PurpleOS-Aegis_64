#!/usr/bin/env python3
"""Animated full-OS build dashboard for Purple OS / Aegis64."""
import os
import re
import shutil
import subprocess
import sys
import threading
import time

SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"
BAR_WIDTH = min(46, max(24, shutil.get_terminal_size((100, 24)).columns - 54))

PURPLE = "\033[38;5;141m"
CYAN   = "\033[38;5;81m"
GREEN  = "\033[38;5;114m"
RED    = "\033[38;5;203m"
DIM    = "\033[2m"
BOLD   = "\033[1m"
RESET  = "\033[0m"

STAGES = [
    ("cmd.dtbase",       ["python3", "scripts/generate_cmd_dtbase.py", "build/cmd.dtbase"], 1),
    ("APDRV drivers",    ["python3", "scripts/build_apdrv.py", "--signing-key", "{KEY}"], 260),
    ("Kernel + EFI",     ["python3", "scripts/build_aegis_efi.py", "--build-kernel", "--build-std", "--development", "--signing-key", "{KEY}"], 80),
    ("Voidgate",         ["python3", "scripts/build_voidgate_services.py", "--all", "--signing-key", "{KEY}"], 30),
    ("AegisFS v4 disk",  ["python3", "build/mkaegisfs_disk", "target/purpleos-aegis64-system.img", "--format", "v4",
                          "--signing-key", "{KEY}", "--applications-dir", "build/applications",
                          "--kernel", "target/x86_64-unknown-none/debug/aegis64",
                          "--kernel-signature", "target/kernel.sig",
                          "--https-roots", "target/https-roots.pem",
                          "--voidgate-services", "build/services_voidgate"], 10),
    ("UEFI disk",        ["python3", "scripts/build_uefi_disk.py",
                          "target/purpleos-aegis64-uefi.img", "target/purpleos-aegis64-esp.img",
                          "--development", "--loader", "target/Aegisx64.efi",
                          "--system-disk", "target/purpleos-aegis64-system.img"], 5),
]

def fmt_bar(pct):
    pct = max(0.0, min(1.0, pct))
    filled = int(round(pct * BAR_WIDTH))
    head = "▸" if 0 < filled < BAR_WIDTH else ""
    body = "█" * max(0, filled - len(head))
    empty = "░" * (BAR_WIDTH - len(body) - len(head))
    return f"{PURPLE}{body}{CYAN}{head}{DIM}{empty}{RESET}"

def fmt_time(sec):
    m, s = divmod(int(sec), 60)
    return f"{m:02d}:{s:02d}"

def extract_item(line):
    m = re.search(r"build/drivers_apdrv/([^\s)]+)", line)
    if m: return m.group(1)
    m = re.search(r"Compiling\s+([^\s]+(?:\s+v[\d.]+)?)", line)
    if m: return m.group(1)
    m = re.search(r"drivers-modules/([^\s/]+)", line)
    if m: return f"driver:{m.group(1)}"
    clean = re.sub(r"^\[(?:OK|build)\]\s*", "", line).strip()
    return clean[:48]

def run_stage(idx, total, label, cmd, est_units, env):
    state = {"done": False, "item": "starting...", "units": 0, "rc": 0, "last_lines": []}
    t0 = time.time()

    def worker():
        proc = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)
        for raw in proc.stdout:
            line = raw.rstrip("\n")
            if not line.strip():
                continue
            state["last_lines"].append(line)
            if len(state["last_lines"]) > 12:
                state["last_lines"].pop(0)
            if any(k in line for k in ("[OK]", "Compiling ", "Finished ", "Generated ", "merged ")):
                state["units"] += 1
            state["item"] = extract_item(line)
        proc.wait()
        state["rc"] = proc.returncode
        state["done"] = True

    th = threading.Thread(target=worker, daemon=True)
    th.start()

    tick = 0
    while not state["done"]:
        sp = SPINNER[tick % len(SPINNER)]
        # Smooth progress: real units capped at 96% until process exits
        pct = min(0.96, state["units"] / max(1, est_units))
        elapsed = fmt_time(time.time() - t0)
        bar = fmt_bar(pct)
        item = state["item"][:40].ljust(40)
        sys.stdout.write(
            f"\r{CYAN}{sp}{RESET} {BOLD}[{idx}/{total}]{RESET} {label:<16} {bar} "
            f"{BOLD}{pct*100:5.1f}%{RESET} {DIM}{elapsed}{RESET} {CYAN}{item}{RESET}\033[K"
        )
        sys.stdout.flush()
        time.sleep(0.08)
        tick += 1

    th.join()
    elapsed = fmt_time(time.time() - t0)
    if state["rc"] == 0:
        sys.stdout.write(
            f"\r{GREEN}✔{RESET} {BOLD}[{idx}/{total}]{RESET} {label:<16} {fmt_bar(1.0)} "
            f"{GREEN}100.0%{RESET} {DIM}{elapsed}{RESET} {DIM}done{RESET}\033[K\n"
        )
    else:
        sys.stdout.write(
            f"\r{RED}✘{RESET} {BOLD}[{idx}/{total}]{RESET} {label:<16} {RED}FAILED (exit {state['rc']}){RESET} {DIM}{elapsed}{RESET}\033[K\n"
        )
        print("\n".join(state["last_lines"]), file=sys.stderr)
        sys.exit(state["rc"])

def main():
    key = os.environ.get("AEGIS_CREATOR_PRIVATE_KEY", os.path.abspath("keys/creator_private_key.pem"))
    env = os.environ.copy()
    env.setdefault("RUSTC_BOOTSTRAP", "1")
    env["AEGIS_CREATOR_PRIVATE_KEY"] = key

    print(f"\n{PURPLE}{BOLD}  ◆ Purple OS / Aegis64 — Full Build Pipeline{RESET}\n")
    t_all = time.time()
    for i, (label, raw_cmd, est) in enumerate(STAGES, 1):
        cmd = [c.format(KEY=key) for c in raw_cmd]
        run_stage(i, len(STAGES), label, cmd, est, env)
    print(f"\n{GREEN}{BOLD}  ✔ Build complete in {fmt_time(time.time() - t_all)}{RESET}\n")

if __name__ == "__main__":
    main()
