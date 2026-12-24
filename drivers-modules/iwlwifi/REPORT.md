# Intel & Killer Wi-Fi (`iwlwifi`) — APDRV ABI v3 Skeleton & PCI Catalog

Clean-room driver skeleton and complete PCI identification catalog covering Intel
Wi-Fi generations (PRO/Wireless 2200BG through Wi-Fi 7 BE200/BE201/BE202) and
Intel-based Killer Wi-Fi rebrands (`subvendor = 0x1A56`).

## Status
- **Implemented**:
  - `src/pci_ids.rs`: 39 unique Intel Wi-Fi PCI device IDs (`0x8086`) + 17 Killer
    subsystem IDs (`0x1A56`).
  - `src/lib.rs`: APDRV ABI v3 entry points (`driver_probe`, `driver_init`,
    `driver_fini`, `apdrv_remove`, `apdrv_suspend`, `apdrv_resume`,
    `apdrv_shutdown`), BAR0 MMIO mapping, Intel CSR reads (`CSR_HW_IF_CONFIG_REG`,
    `CSR_INT`, `CSR_GP_CNTRL`, `CSR_HW_REV`, `CSR_HW_REV_WA_REG`), RF-kill and
    MAC clock-ready status checks, and TLV firmware header validation via
    `firmware_request`.
- **Not yet implemented (Wave 7)**:
  - DMA TX/RX rings, firmware upload & ALIVE handshake, `wlan_register` ABI, and
    802.11 MAC/MLME (scan, auth/assoc, WPA2/WPA3).

## Intel Wi-Fi Families Sorted
- **Wi-Fi 7 (802.11be / `be200-mld`)**: BE200 (`0x272B`), BE202 (`0x2729`), BE201 CNVi (`0xA840`, `0xE440`, `0x7740`)
- **Wi-Fi 6E (`ax210-mvm`, `ax411-mvm`)**: AX210 (`0x2725`), AX211 CNVi (`0x51F0`, `0x51F1`, `0x54F0`, `0x7AF0`, `0x7E40`), AX411 CNVi DCT (`0x7A70`)
- **Wi-Fi 6 (`ax200-mvm`)**: AX200 (`0x2723`), AX201 CNVi (`0x02F0`, `0x06F0`, `0x34F0`, `0x43F0`, `0xA0F0`)
- **Wi-Fi 5 Wave 2 (`9000-mvm`)**: 9260 (`0x2526`), 9560/9461/9462 CNVi (`0x9DF0`, `0xA370`, `0x31DC`)
- **Wi-Fi 5 (`8000-mvm`, `7000-mvm`)**: 8265 (`0x24FD`), 8260 (`0x24F3`, `0x24F4`), 7265 (`0x095A`, `0x095B`), 3168 (`0x24FB`), 3165 (`0x3165`, `0x3166`), 7260 (`0x08B1`, `0x08B2`)
- **Legacy (`legacy`)**: 2200BG (`0x4220`), 5100 (`0x4232`, `0x4237`), 6200 (`0x422C`, `0x4239`), 6300 (`0x422B`, `0x4238`)

## Killer Wi-Fi Series (Intel Silicon, `subvendor = 0x1A56`)
- **BE1750w/x** (`0x1773`/`0x1774` on BE200), **BE1750s/i** (`0x1791`/`0x1792` on BE201 CNVi)
- **AX1690s/i** (`0x1691`/`0x1692` on AX411 CNVi)
- **AX1675s/i** (`0x1671`/`0x1672` on AX211 CNVi), **AX1675w/x** (`0x1673`/`0x1674` on AX210)
- **AX1650s/i** (`0x1651`/`0x1652` on AX201 CNVi), **AX1650w/x** (`0x1653`/`0x1654` on AX200)
- **1550** (`0x1550` on 9260), **1550s/i** (`0x1551`/`0x1552` on 9560 CNVi)

> **Exclusion note**: Legacy Qualcomm-era Killer cards (e.g., 1435, 1525, 1535) use
> Atheros (`0x168C`) silicon and belong in a future `ath10k` driver, not `iwlwifi`.
