# Purple OS Architecture Decisions

> **2026-12-16:** decisions record. GPU packaging below is superseded:
> the `gpu.apdrv` concatenation is retired in favor of the signed
> `GPU.apdrvb` bundle (`docs/APDRVB_FORMAT_SPECIFICATION.md`,
> `docs/DRIVER_ABI.md`). Software rendering remains the shipping path.
> Decisions 3, 5 and 6 are as-of the audited base commit: AegisFS now
> ships v2/v3/v4 (`src/fs/aegisfs_v4.rs`), AegisDetect verifies
> public-key signatures (Creator RSA-2048; Ed25519 publisher keys for
> app bundles) rather than an HMAC anchor, and APDRV format/ABI specs
> exist (`docs/DRIVER_ABI.md`).

The native desktop retains a software rendering path while Intel and AMD hardware backends are developed. GPU category packaging and a verified render queue are separate concerns.

> **Update (2026-12-13):** AegisFS v3/v4 have since been implemented in the unified driver `src/fs/aegisfs_v4.rs` (formerly `aegisfs_v2.rs`); decision 3 below reflects the base commit audit time. See `docs/AEGISFS_V3_CONTRACT.md`.

## Decision record
1. Repository branch used for this audit: `Aegis_Purple`
2. Base commit used for evidence: `409c0cd00a7a074d50f2b8e0838aff466145e017`
3. AegisFS v2 is the only fully visible filesystem implementation in the checked-in codebase at this time.
4. The repository contains a substantial kernel implementation, but the formal v3 architecture and boot-image docs required by the mission are missing.
5. `AegisDetect` uses an HMAC-SHA256 trust-anchor model with a default key string embedded in source; this is not equivalent to a production-grade public-key trust chain.
6. `APDRV` exists and is loader-oriented, but a formal package spec and signed package validation workflow are not fully documented in the checked-in files.
7. The project is already more advanced than a stubbed or toy OS; however any v3 and boot-image expansion should wait for a formal specification gate.

## Relevant source files reviewed
- `Makefile`
- `README.md`
- `docs/AEGISFS_DESIGN.md`
- `src/kernel/main.c`
- `src/fs/aegisfs_v2.c`
- `src/drivers/apdrv.c`
- `src/security/aegis_detect.c`

## Decision status
- v2 preservation: yes, `AegisFS v2` is present and preserved as a clear, distinct implementation.
- v3 specification: blocked by missing architecture docs and design freeze documents.
- boot-image architecture: blocked by missing plan docs.
- mission gate: repository forensics passed, specification gate requires missing docs to be added or recovered before proceeding into v3/boot implementation.
