# APDRVB Driver Bundle Format Specification (v1)

Category-organized container for independently signed `.apdrv` driver
modules. One bundle per category (see `docs/DRIVER_CATEGORIES.md`),
staged as `/System/Drivers/<Category>.apdrvb` on AegisFS.

**Status (2026-12-24): implemented and kernel-loaded with hardware-matched filtering.**
The loader (`src/kernel/apdrv.rs`, `load_matching_drivers`) initializes
`driver_model::init()` before bundle discovery, then discovers every
staged `*.apdrvb` (and legacy standalone `*.apdrv`) in `/System/Drivers/`
in name order — no kernel boot table. Inside `load_bundle()`, bundle-level
validation runs first (signature, header, `total_size`, CRC-32, manifest
bounds, duplicate/overlap checks). Before calling `load_binary()` on a
member, `member_matches_present_hardware()` checks the member against
discovered `driver_model` PCI devices without allocating PMM frames or
mapping W^X pages:
- **ABI v3:** inspects `ApdrvMetaV3` / `ApdrvMatchV3` directly in `.rodata`
  using the same matching logic as `v3_match_score()`. Members with
  `match_count == 0` (non-PCI/ISA/USB/virtual) are never skipped.
- **Legacy (`abi_major < 3`):** checks `packed_vendor_device` with `0xFFFF`
  wildcard support; `0000:0000` (non-PCI/virtual/filesystem/core) members
  are never skipped.
- Malformed headers/metadata fall through to `load_binary()` so validation
  errors are still logged, and manual `insmod` loads bypass filtering.
- Each bundle emits one concise summary line (`loaded`, `skipped (no
  matching hardware)`, `rejected`).

`build/mkaegisfs_disk` stages the bundles in `build/drivers_apdrv/*.apdrvb`
**instead of** individual `.apdrv` files when bundles exist (staging both
would let legacy fixtures shadow bundle members); standalone staging is the
dev fallback only. Member binding after load uses specificity-ordered PCI
probing (exact > wildcard) — see `docs/DRIVER_ABI.md`.

## Layout

```
[Header 48B][Manifest][pad][Member 0 .apdrv][pad]...[Member N .apdrv][pad]
[512-byte hex signature trailer]
```

All offsets/sizes are from container start (signature trailer excluded).

### Header (48 bytes, little-endian)

| Off | Field | Value |
|---:|---|---|
| 0 | magic | `"APDRVB01"` |
| 8 | version | 1 |
| 12 | header_size | 48 |
| 16 | category_id | registry numeric ID (`scripts/apdrvb_registry.py`) |
| 20 | member_count | 0..=256 |
| 24 | manifest_offset | ≥ 48 |
| 28 | manifest_size | member_count × 56, ≤ 256 KiB |
| 32 | total_size | container size excl. signature; ≤ 4 MiB |
| 36 | flags | bit0: bundle signed |
| 40 | crc32 | CRC-32 of container[0..total_size] with this field zeroed |
| 44 | reserved | 0 |

### Manifest entry (56 bytes each)

| Off | Field |
|---:|---|
| 0 | name[32] — member module name (NUL-padded, unique) |
| 32 | offset u32 (8-byte aligned) |
| 36 | size u32 (≤ 1 MiB) |
| 40 | member CRC-32 |
| 44 | packed target: vendor<<16 \| device (informational; member header authoritative) |
| 48 | ABI major (from member header) |
| 52 | reserved (0) |

### Members

Complete `.apdrv` images (header 240 B + sections + own 512-hex
signature), stored verbatim at manifest offsets, 8-byte aligned,
non-overlapping, within `total_size`.

### Signature

RSA-2048 PKCS#1 v1.5 + SHA-256 over all preceding bytes; 256-byte
signature hex-encoded (512 chars) appended. Verified against the
kernel Creator modulus via AegisDetect (`verify_driver` semantics)
**before** manifest contents are trusted. Each member is then
independently signature-verified by the existing APDRV pipeline.

## Trust / partial acceptance

- Bundle signature invalid → whole bundle rejected.
- Bundle valid, member signature/CRC/ABI invalid → that member
  rejected with distinct diagnostic; other members continue.
- CRC is corruption detection only, never authenticity.
- Unknown category_id (> registry range) → diagnostic warning,
  loading continues on member metadata (no kernel rebuild to
  recognize new categories). category_id 0 → invalid bundle.

## Limits

Total ≤ 4 MiB · manifest ≤ 256 KiB · members ≤ 256 · member ≤ 1 MiB.
Checked arithmetic everywhere; violations reject with diagnostics,
never panic or exhaust memory (whole bundle buffer ≤ cap).

## Compatibility

Standalone `.apdrv` loading retained. GPU `APDRVGPU` concatenation
retired: its two members become ordinary GPU bundle members.
