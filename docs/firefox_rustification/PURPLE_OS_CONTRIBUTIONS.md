# Purple OS Original Contributions

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

The Purple OS author (`IIT2011`) and Purple OS contributors authored:
- **Aegis_64 Kernel & Operating System:** `src/kernel/`, `src/mm/`, `src/fs/`, `src/net/`, `src/drivers/`, `src/compositor/`, `boot/uefi/`.
- **Userspace ABI, SDK & Runtime Foundations:** `sdk/gui/`, `sdk/purple_gecko_shim/` (MPL-2.0), `sdk/purple_crt/` (`crt0.c`, `purple_libc.h`), and `SYS_FUTEX` (`202`) / `SYS_PURPLE_NET_DNS_RESOLVE` (`0x1066`).
- **Independent Custom Demonstrator:** `Apps Sources/firefox/` (a Pure-Rust browser application distinct from official Mozilla Firefox/Gecko, formerly `Apps Sources/purple-gecko-browser/`).
