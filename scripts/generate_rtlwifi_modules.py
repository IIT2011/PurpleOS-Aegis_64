#!/usr/bin/env python3
"""Generate individual Realtek Wi-Fi APDRV module descriptors from pci_ids.rs."""

import json
import re
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PCI_IDS_RS = REPO / "drivers-modules" / "rtlwifi" / "src" / "pci_ids.rs"
OUT_JSON = REPO / "drivers-modules" / "rtlwifi" / "modules_34.json"


def main() -> None:
    src = PCI_IDS_RS.read_text(encoding="utf-8")
    blocks = re.findall(r"RealtekWifiDevice\s*\{(.*?)\}", src, flags=re.S)
    modules = []
    used = set()
    for blk in blocks:
        if "pub device_id:" in blk:
            continue
        dev_m = re.search(r"device_id:\s*(0x[0-9A-Fa-f]+)", blk)
        name_m = re.search(r'name:\s*"([^"]+)"', blk)
        fw_m = re.search(r'firmware_name:\s*"([^"]+)"', blk)
        assert dev_m and name_m and fw_m, f"Bad block: {blk}"
        dev_id = int(dev_m.group(1), 16)
        mod_name = f"rtl-{dev_id:04x}"
        assert mod_name not in used, f"Duplicate {mod_name}"
        used.add(mod_name)
        modules.append({
            "name": mod_name,
            "apdrv": f"{mod_name}.apdrv",
            "brand": "realtek",
            "vendor": "0x10EC",
            "device": f"0x{dev_id:04X}",
            "firmware_name": fw_m.group(1),
            "desc": name_m.group(1),
        })

    OUT_JSON.write_text(json.dumps(modules, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote {len(modules)} Realtek Wi-Fi modules to {OUT_JSON}")


if __name__ == "__main__":
    main()
