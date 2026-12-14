# AI Resume — PurpleFS v4 (read this first for filesystem work)

Last updated: 2026-12-14. Branch `Aegis_Purple`. This file is the
handoff for any AI/human session touching PurpleFS. Gecko/Firefox
handoff lives in the applications repo (`applications/firefox/AI_RESUME.md`);
repository separation policy in `docs/APP_REPOSITORY_SEPARATION.md`.

## Status in one paragraph

PurpleFS v4 is **Locked In** (architecture/format finalized after
adversarial review; does not mean immutable or proven bug-free).
The unified driver `src/fs/purplefs_v4.rs` implements on-disk
v2/v3/v4 (builder default v3, `--format v4` explicit; no in-place
v2/v3→v4 converter, per-file copy migration only). Application
sources live in the sibling **Aegis_Purple-Applications** repo —
this repo holds OS + interfaces + packaged artifacts only.

## What has been done (all in `src/fs/purplefs_v4.rs` unless noted)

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

## Known remaining defect (documented, not yet fixed)

Legacy-mapped (v2/v3 layout) files on **v3** volumes share the
in-place pattern for indirect/double-indirect table blocks:
snapshots freeze bitmap/inode/root only, so plain legacy writes
after a v3 snapshot can mutate shared indirect tables. Publish and
truncate paths are safe. Fixing this needs snapshot-aware COW for
legacy tables — separate authorization, do not improvise.

## Tests

In-kernel fault suite `run_journal_fault_tests()` (boot QEMU,
shell `native test`, test 21/22): cases #1–#39.

- Verified passing in QEMU (v3 and v4 boot images, RAM-disk
  simulated): #1–#37, suite 24/25 (only pre-existing network
  telemetry test 6/10 fails).
- **Pending at handoff:** cases #38/#39 and the final COW build
  compiled (`cargo check` exit 0) but the confirming QEMU rerun
  was stopped by user request before completion — rerun before
  claiming full-suite verification. First #38 run failed only on
  a test-expectation bug (read at EOF), since fixed.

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
6. `python3 build/mkpfs2_disk <img> [--format v4] --signing-key target/ci-creator.pem --kernel target/x86_64-unknown-none/debug/aegis64 --kernel-signature target/kernel.sig`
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
- `src/fs/purplefs_v4.rs` has pre-existing rustfmt drift — do not
  run formatting sweeps.

## Key files

| File | Role |
|---|---|
| `src/fs/purplefs_v4.rs` | Unified v2/v3/v4 driver + tests #1–#39 |
| `boot/uefi/system_disk.rs` | Loader parser (v2/v3/v4, tree boot files) |
| `build/mkpfs2_disk` | Image builder (`--format v2\|v3\|v4`, sparse v4) |
| `docs/PURPLEFS_V3_CONTRACT.md` | Format/compatibility contract (authoritative) |
| `docs/PURPLEFS_DESIGN.md` | Historical v2-only design (superseded banner) |
| `docs/APP_REPOSITORY_SEPARATION.md` | OS/apps repository ownership |
