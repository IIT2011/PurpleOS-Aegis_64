# AI Resume — AegisFS v4 (read this first for filesystem work)

Last updated: 2026-12-23. Branch `Aegis_Purple`. This file is the
handoff for any AI/human session touching AegisFS. Gecko/Firefox
handoff lives in the applications repo (`applications/firefox/AI_RESUME.md`);
repository separation policy in `docs/APP_REPOSITORY_SEPARATION.md`.

## ARM64 port status (2026-12-23)

The kernel now builds for both `x86_64-unknown-none` and the custom
`aarch64-aegis64.json` target (same source layout; all ARM code lives in
`src/arch/aarch64/`). Verified in QEMU `virt`: PL011 console, DTB discovery
(RAM/UART/GICv2/CPUs/PSCI), GICv2 + 100 Hz generic timer, PSCI SMP (4 cores),
bitmap PMM + bump heap with `#[global_allocator]`, stage-1 MMU identity map,
and `AegisSchedARM64` (cooperative + timer-IRQ preemption). Open: preemption
fairness (A:B ~ 1:50), VMM/user mode, and the ARM ports of AegisDetect,
PurpleDetect, the APDRV loader, AegisFS v4 and the storage modules (delegated
subagent work, not yet integrated). Naming: `Aegisx64`/`AegisSchedx64` for
x86_64, `AegisARM64`/`AegisSchedARM64` for ARM64; repository renamed
`PurpleOS-Aegis-x86_64-ARM`. QEMU dev boot needs a DTB loaded at 0x44000000
(QEMU does not pass x0 to ELF kernels).

**Paused 2026-12-23:** the delegated ARM64 port of AegisDetect, PurpleDetect,
the APDRV/APDRVB loader, AegisFS v4, the minimal FS driver and the ARM64
module builds was cancelled before completion; no partial agent edits were
kept. Resume by re-delegating those subsystems (kernel side owns `src/`,
module builds own `drivers-modules/`), keeping both targets green. Checkpoint
pushed: `8292d5a7` on `Aegis_Purple`.

## Status in one paragraph

AegisFS v4 is **Locked In** (architecture/format finalized after
adversarial review; does not mean immutable or proven bug-free).
The unified driver `src/fs/aegisfs_v4.rs` implements on-disk
v2/v3/v4 (builder default v3, `--format v4` explicit; no in-place
v2/v3→v4 converter, per-file copy migration only). Application
sources live in the sibling **Aegis_Purple-Applications** repo —
this repo holds OS + interfaces + packaged artifacts only.

## What has been done (all in `src/fs/aegisfs_v4.rs` unless noted)

1. **v2 hardening**: inode CRCs, journal preflight, durable-flush
   gating, atomic truncate/replace, read-only integrity checker.
2. **v3**: in-place upgrade, non-consuming snapshots, LZSS
   compression via transactional `publish_replacement`.
3. **v4**: u64 geometry (64 TiB volume / 8 TiB file), segmented
   bitmap directory, 4-level tree mapping, 63-entry journal,
   sparse-aware copy, interval-based bounded-memory validation.
4. **PF-01**: tree leaf validation on every read path (range,
   not-metadata, live-allocated; cross-inode ownership via merged
   other-inode intervals computed once per read call). Intermediate
   pointers are metadata-checked before being followed.
5. **PF-02**: journal recovery fails closed on corrupt nonzero
   magic and idle-with-entries; all-zero headers and the exact
   legacy builder idle-header pattern (CRC@68) still mount.
6. **PF-03**: snapshot table semantic validation (unique IDs/names,
   name charset/length, checked inode-range arithmetic), create-time
   duplicate-name and generation-exhaustion guards; mount-time
   core-geometry disjointness.
7. **Snapshot pointer-page COW**: `write_tree_file_at` and
   `tree_prune` clone any pointer page still referenced by a
   snapshot's frozen inode tree (`snapshot_tree_ptrs`) instead of
   modifying it in place; clones publish in the same journal tx.
8. **Legacy table COW (v3)**: plain legacy writes clone any
   single/double-indirect table block still referenced by a
   snapshot's frozen inode (`snapshot_legacy_tables`) before
   modifying it, in the same journal tx. (Found via case #38:
   restoring an older snapshot also failed integrity because the
   fresh bitmap clone lacked bits for newer snapshots' frozen
   metadata blocks — restore now marks every snapshot's metadata
   blocks in the clone.)

## Known remaining defects

None known in the paths exercised by the test suite. This is not a claim
that the filesystem is defect-free: the documented design limitations in
`docs/AEGISFS_V3_CONTRACT.md` §Known limitations remain (per-block rather
than whole-write atomicity, pre-existing duplicate references detected
only on truncate/check, no v2/v3→v4 in-place converter, unproven physical
power-loss behavior, and the rest). The former legacy-mapped v3
indirect-table defect is fixed (item 8 above, case #40). Publish, truncate
and compressed splice paths were already safe (whole-file publish /
inode-only mutation with frozen inode copies).

## Tests

In-kernel fault suite `run_journal_fault_tests()` (boot QEMU,
shell `native test`, test 21/22): cases #1–#40.

- Verified passing in QEMU (RAM-disk simulated volumes): #1–#40,
  suite 24/25 (only pre-existing network telemetry test 6/10
  fails). #38/#39 confirmed 2026-12-14 after the restore-bitmap
  fix (item 8); #40 added and verified RED→GREEN same day.

## How to build / test

```bash
cargo check --target x86_64-unknown-none
```

Kernel builds require `assets/branding/purple-os-logo.rgba`
(tracked; do not delete). QEMU workflow uses ephemeral signing
**only** for the test image, then restores artifacts:

1. Back up `src/crypto/creator.rs` + `build/cmd.dtbase`.
2. `openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out target/ci-creator.pem`
3. Patch the CREATOR_RSA_MODULUS in `creator.rs` to the new key.
4. `AEGIS_CREATOR_PRIVATE_KEY=$PWD/target/ci-creator.pem python3 scripts/generate_cmd_dtbase.py build/cmd.dtbase`
5. `python3 scripts/build_aegis_efi.py --build-kernel --development --signing-key target/ci-creator.pem`
6. `python3 build/mkaegisfs_disk <img> [--format v4] --signing-key target/ci-creator.pem --kernel target/x86_64-unknown-none/debug/aegis64 --kernel-signature target/kernel.sig`
7. `python3 scripts/build_uefi_disk.py --development --loader target/Aegisx64.efi --system-disk <img> <uefi.img> <esp.img>`
8. Boot QEMU (OVMF, snapshot mode), send `native test`, expect
   `24/25` with test 21 PASSED (network 6/10 pre-existing failure).
9. **Restore backups byte-identically and delete the ephemeral
   key.** Never commit patched signing artifacts.

## Hard constraints

- No v5, no format/layout changes, no API redesign without explicit
  authorization. Smallest correct fix only; reuse existing journal.
- Do not claim hardware power-loss durability — evidence is
  RAM-disk fault injection + QEMU flush semantics only.
- Do not reintroduce application sources into this repo
  (`$PURPLE_APPS_DIR`, sibling applications repo).
- Preserve unrelated work; do not touch Firefox/Gecko trees or
  signing artifacts outside the ephemeral test workflow above.
- `src/fs/aegisfs_v4.rs` has pre-existing rustfmt drift — do not
  run formatting sweeps.

## Key files

| File | Role |
|---|---|
| `src/fs/aegisfs_v4.rs` | Unified v2/v3/v4 driver + tests #1–#40 |
| `boot/uefi/system_disk.rs` | Loader parser (v2/v3/v4, tree boot files) |
| `build/mkaegisfs_disk` | Image builder (`--format v2\|v3\|v4`, sparse v4) |
| `docs/AEGISFS_V3_CONTRACT.md` | Format/compatibility contract (authoritative) |
| `docs/AEGISFS_DESIGN.md` | Historical v2-only design (superseded banner) |
| `docs/APP_REPOSITORY_SEPARATION.md` | OS/apps repository ownership |
