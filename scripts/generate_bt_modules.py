#!/usr/bin/env python3
"""Generate individual Intel & Realtek Bluetooth APDRV module descriptors."""

import json
import re
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent


def extract_modules(src_path: Path, struct_name: str, prefix: str, vendor: str, brand: str, out_path: Path) -> None:
    src = src_path.read_text(encoding="utf-8")
    blocks = re.findall(rf"{struct_name}\s*\{{(.*?)\}}", src, flags=re.S)
    modules = []
    used = set()
    for blk in blocks:
        if "pub product_id:" in blk:
            continue
        pid_m = re.search(r"product_id:\s*(0x[0-9A-Fa-f]+)", blk)
        name_m = re.search(r'name:\s*"([^"]+)"', blk)
        fw_m = re.search(r'(?:firmware_hint|firmware_name):\s*"([^"]+)"', blk)
        assert pid_m and name_m and fw_m, f"Bad block in {src_path}: {blk}"
        pid = int(pid_m.group(1), 16)
        mod_name = f"{prefix}-{pid:04x}"
        assert mod_name not in used, f"Duplicate {mod_name}"
        used.add(mod_name)
        modules.append({
            "name": mod_name,
            "apdrv": f"{mod_name}.apdrv",
            "brand": brand,
            "vendor": vendor,
            "device": f"0x{pid:04X}",
            "firmware_name": fw_m.group(1),
            "desc": name_m.group(1),
        })

    out_path.write_text(json.dumps(modules, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote {len(modules)} {brand} Bluetooth modules to {out_path}")


def main() -> None:
    extract_modules(
        REPO / "drivers-modules" / "btintel" / "src" / "usb_ids.rs",
        "IntelBtDevice",
        "btintel",
        "0x8087",
        "intel",
        REPO / "drivers-modules" / "btintel" / "modules_19.json",
    )
    extract_modules(
        REPO / "drivers-modules" / "btrtl" / "src" / "usb_ids.rs",
        "RealtekBtDevice",
        "btrtl",
        "0x0BDA",
        "realtek",
        REPO / "drivers-modules" / "btrtl" / "modules_13.json",
    )


if __name__ == "__main__":
    main()
