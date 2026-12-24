#!/usr/bin/env python3
"""Generate the 56-module Intel & Killer Wi-Fi manifest from pci_ids.rs.

Single source of truth: reads `drivers-modules/iwlwifi/src/pci_ids.rs` and emits
`drivers-modules/iwlwifi/modules_56.json` containing 39 Intel + 17 Killer
individual APDRV module descriptors for `WiFi.apdrvb` (`NETWORK_WIFI`).
"""

import json
import re
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PCI_IDS_RS = REPO / "drivers-modules" / "iwlwifi" / "src" / "pci_ids.rs"
OUT_JSON = REPO / "drivers-modules" / "iwlwifi" / "modules_56.json"

# Maps Killer `base_intel_model` -> underlying Intel primary PCI device_id.
KILLER_BASE_TO_DEVID = {
    "BE200": 0x272B,
    "BE201 CNVi": 0xA840,
    "AX411 CNVi": 0x7A70,
    "AX210": 0x2725,
    "AX211 CNVi": 0x51F0,
    "AX200": 0x2723,
    "AX201 CNVi": 0x02F0,
    "9260": 0x2526,
    "9560 CNVi": 0x9DF0,
}


def slugify(text: str) -> str:
    s = text.lower()
    s = s.replace("/", "-").replace("(", " ").replace(")", " ")
    s = re.sub(r"[^a-z0-9]+", "-", s).strip("-")
    return s


def main() -> None:
    src = PCI_IDS_RS.read_text(encoding="utf-8")

    # Parse INTEL_WIFI_DEVICES blocks
    intel_blocks = re.findall(
        r"IntelWifiDevice\s*\{(.*?)\}", src, flags=re.S
    )
    intel_mods = []
    used_names = set()
    for blk in intel_blocks:
        if "pub device_id:" in blk:
            continue
        dev_m = re.search(r"device_id:\s*(0x[0-9A-Fa-f]+)", blk)
        name_m = re.search(r'name:\s*"([^"]+)"', blk)
        cnvi_m = re.search(r"cnvi:\s*(true|false)", blk)
        fw_m = re.search(r'firmware_prefix:\s*"([^"]+)"', blk)
        assert dev_m and name_m and cnvi_m and fw_m, f"Bad block: {blk}"
        dev_id = int(dev_m.group(1), 16)
        name = name_m.group(1)
        cnvi = cnvi_m.group(1) == "true"
        fw = fw_m.group(1)

        mod_name = f"iwl-{dev_id:04x}"
        assert mod_name not in used_names, f"Duplicate module name {mod_name}"
        used_names.add(mod_name)

        intel_mods.append({
            "name": mod_name,
            "apdrv": f"{mod_name}.apdrv",
            "brand": "intel",
            "vendor": "0x8086",
            "device": f"0x{dev_id:04X}",
            "subvendor": None,
            "subdevice": None,
            "cnvi": cnvi,
            "firmware_prefix": fw,
            "desc": name,
        })

    # Parse KILLER_SUBSYSTEMS blocks
    killer_blocks = re.findall(
        r"KillerSubsystem\s*\{(.*?)\}", src, flags=re.S
    )
    killer_mods = []
    for blk in killer_blocks:
        if "pub subvendor_id:" in blk:
            continue
        sv_m = re.search(r"subvendor_id:\s*PCI_SUBVENDOR_KILLER", blk)
        sd_m = re.search(r"subdevice_id:\s*(0x[0-9A-Fa-f]+)", blk)
        name_m = re.search(r'killer_name:\s*"([^"]+)"', blk)
        base_m = re.search(r'base_intel_model:\s*"([^"]+)"', blk)
        cnvi_m = re.search(r"cnvi:\s*(true|false)", blk)
        assert sv_m and sd_m and name_m and base_m and cnvi_m, f"Bad block: {blk}"
        subdev_id = int(sd_m.group(1), 16)
        name = name_m.group(1)
        base = base_m.group(1)
        cnvi = cnvi_m.group(1) == "true"
        base_devid = KILLER_BASE_TO_DEVID[base]

        mod_name = f"killer-{subdev_id:04x}"
        assert mod_name not in used_names, f"Duplicate module name {mod_name}"
        used_names.add(mod_name)

        killer_mods.append({
            "name": mod_name,
            "apdrv": f"{mod_name}.apdrv",
            "brand": "killer",
            "vendor": "0x8086",
            "device": f"0x{base_devid:04X}",
            "subvendor": "0x1A56",
            "subdevice": f"0x{subdev_id:04X}",
            "cnvi": cnvi,
            "base_intel_model": base,
            "desc": f"{name} (Intel {base} silicon)",
        })

    modules = intel_mods + killer_mods
    assert len(intel_mods) == 39, f"Expected 39 Intel modules, got {len(intel_mods)}"
    assert len(killer_mods) == 17, f"Expected 17 Killer modules, got {len(killer_mods)}"
    assert len(modules) == 56, f"Expected 56 total modules, got {len(modules)}"

    OUT_JSON.write_text(json.dumps(modules, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote {len(modules)} modules ({len(intel_mods)} Intel + {len(killer_mods)} Killer) to {OUT_JSON}")


if __name__ == "__main__":
    main()
