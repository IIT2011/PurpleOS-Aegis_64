# AegisFS v4 — Implemented Contract (locked in)

**Filesystem:** AegisFS · **Codename:** AegisFS64V4

> **Signature history (2026-12-18).** The filesystem was renamed from
> PurpleFS to AegisFS. The 16-byte on-disk signature is now
> `AEGISFS\0PFS<version>\0\0\0\0`. Volumes written before the rename carry
> `PURPLEFS\0PFS<version>\0\0\0` and are rejected by the current loader and
> driver; rebuild and re-sign the image to migrate. The version field and
> every other on-disk structure are unchanged - this is a name change, not a
> new format version.

Describes only behavior implemented and tested in the current tree
(`src/fs/aegisfs_v4.rs`, UEFI loader in `boot/uefi/system_disk.rs`, builder
`build/mkaegisfs_disk`). Hardware power-loss behavior is **not** claimed:
evidence is RAM-disk fault injection + QEMU emulator flush semantics.
This document supersedes the Phase 1a/1b v2 contract; all v2 guarantees
below remain in force unless a v3 section says otherwise.

**Terminology:** “AegisFS v4 — Locked In” means the v4 architecture and
implementation are finalized for now following adversarial review and
QEMU validation. It does not mean immutable, formally proven bug-free,
or permanently unchangeable; documented limitations and
hardware-validation caveats below remain in force.

## On-disk format and compatibility

- v2 geometry, layout, and partition GUID (`PURPLE-OS-FS-V20`) are unchanged.
  v3 is an extension, not a re-layout: superblock version field `3`,
  signature suffix `PFS3` (full signature `AEGISFS\0PFS3\0\0\0\0`), and a
  64-byte superblock extension at offset `0x90`:
  magic `PFSX` (`0x58534650`), features (bit0 snapshots, bit1 compression),
  generation `u64`, active-metadata selector (0 = standard locations,
  1 = alternate), snapshot-table block (`0xFFFFFFFF` = none), alternate
  bitmap/inode-start/root blocks, snapshot count, reserved words, and its
  own CRC32 over the first 52 bytes. The v2 superblock CRC covers
  `[0..0x80]` and is unaffected by the extension.
- Kernel mount and the UEFI loader accept **v2, v3 and v4** images and
  validate fail-closed: version ∈ {2,3,4} matching the signature suffix,
  superblock CRC, and for v3 the extension magic/CRC, feature bits,
  active-metadata selector, alternate locations, and snapshot-table
  location (for v4 the extension at `0xC8`, its CRC and the u64 geometry).
  The loader resolves root files through the active metadata set on v3 and
  the tree-mapped root on v4.
- `upgrade_to_v3()` upgrades a mounted v2 volume in place: allocates the
  snapshot-table block and publishes version 3 + extension (features
  snapshots|compression, generation 1) in one journal transaction.
  Idempotent on v3. Existing files/data are untouched.
- Builder (`build/mkaegisfs_disk`) defaults to `--format v3`; `--format v2`
  still produces v2 images. v3 images are not mountable by v2-only kernels.
- V4 (`--format v4`, sparse builder images via `--v4-total-blocks`):
  ext4 at `0xC8` (u64 geometry), segmented bitmap (3-level directory),
  4-level u64 tree file mapping (inode flags 2/3, root pointer at
  `+0x70`), 63-entry u64-target journal. Format limits 64 TiB volume /
  8 TiB file. There is **no in-place v2/v3→v4 converter**; migration is
  per-file copy (legacy-mapped files on v4 are readable, writes return
  a migration error). Tested-vs-theoretical bounds are recorded in the
  `## Limits` section below and in `AI_RESUME_AEGISFS_V4.md`.

## Transactional write contract (`write_file_at_owned`) — unchanged from v2

- Atomicity granularity is **one logical block**. Each block is copy-on-write:
  contents are staged into a newly allocated block, then bitmap + inode
  (pointer switch, size, CRC) + superblock + any modified pointer tables
  commit in a single journal transaction (≤6 entries; journal cap 7).
- A multi-block write commits a coherent **prefix** block-by-block and then
  returns `Err` on failure. `Err` does **not** mean zero effect: every
  previously committed block is durable and visible. Callers must not assume
  failed writes changed nothing.
- Until a block's transaction commits, readers see the old block, old size,
  and old bitmap. Staged data sits in blocks that are still free in the
  committed bitmap; abort/crash leaves garbage only in free space.
- Sparse extension zero-fills gap blocks through the same per-block path;
  a zero old pointer reads as zeros (never stale device contents).
- Partial-block read-modify-write reads the old block first; read errors
  propagate and leave the old block intact.
- Zero-length writes return `Ok(0)` (creating the file if absent, as before).
- Whole-write atomicity across multiple blocks is **not** provided and
  cannot be provided within one 7-entry journal transaction.

## Truncate contract — unchanged from v2, plus compressed files

- Single journal transaction including bitmap, inode (size/pointers/CRC),
  superblock, and any live pointer tables modified. No pointer table is
  written in place before commit.
- Pre-mutation validation rejects: retained∩freed block references,
  duplicate freed references, duplicate retained data-block references, and
  duplicate *retained table* references (single/root/leaf aliasing) with
  `"Duplicate block reference in truncate range"`. Rejection happens in the
  read-only classification pass, before any mutation.
- Truncate is shrink-only at the driver level (larger sizes are a no-op);
  repeated truncate to the same size is a no-op success.
- Truncating a **compressed** file reads the decompressed logical content
  and re-stores the requested prefix as a new compressed stream
  (see Compression). A corrupt stream makes truncate fail with
  `"Corrupt compressed file"` before any mutation.

## Journal protocol and recovery — unchanged from v2

States: `ACTIVE` (staging) → `COMMITTED` (durable publish point) → applied →
`IDLE`. Ordering per transaction: write ACTIVE + payloads, flush, write
COMMITTED, flush, apply home blocks, flush, write IDLE, flush. Recovery on
every mount: ACTIVE is discarded; COMMITTED is payload-CRC-verified, its
targets range/dup-checked (`Duplicate AegisFS committed journal target`),
replayed idempotently, then cleared. Commits also reject duplicate targets
upfront. Header/payload CRCs are corruption detection, not authentication.

Durability assumptions: whole-device flush is a real barrier (ATA/AHCI/NVMe
only; the trait default is fail-closed `flush_is_durable() == false` and
commits on such devices are rejected, including the raw storage-flush
syscall which returns `-EOPNOTSUPP`). Staged data relies on the commit's
staging flush occurring after the data write. Journal header integrity
assumes 512-byte sector atomicity for the commit-critical first sector.

## Snapshots (`create_snapshot` / `list_snapshots` / `restore_snapshot` /
## `delete_snapshot` / `reclaim_orphan_blocks`) — new in v3

- A snapshot is a frozen copy of the metadata set: bitmap block (including
  the snapshot's own metadata blocks), the 8 inode-table blocks, and the
  root-directory block, plus a 64-byte descriptor in a single table block
  (64 slots scanned; ids are the filesystem generation at creation, which
  increments on every create/restore). At most **16** live snapshots.
  Names are 1–24 chars of `[A-Za-z0-9_-]`.
- `create_snapshot` allocates the frozen copies, flushes them, then
  publishes descriptor + bitmap + updated superblock extension in one
  journal transaction. A crash before publication publishes nothing and
  leaks nothing on disk (the allocations exist only in the RAM bitmap
  copy until the publish tx); a crash during publication is
  journal-atomic.
- While any snapshot exists, the block allocator (`allocate_file_block`,
  `alloc_contiguous`) never hands out a block set in any live snapshot's
  bitmap (snapshot bitmaps are cached in RAM at mount/create). Snapshot
  contents therefore stay intact under overwrites and new allocations.
- `restore_snapshot(id)` is **non-consuming**: it copies the frozen
  metadata set into freshly allocated blocks, flushes them, and flips
  the active set to those fresh blocks in a single-block journal
  transaction (superblock extension only). The snapshot's frozen blocks
  are never made live or writable, so live mutations after a restore
  cannot modify the snapshot, the same snapshot can be re-restored any
  number of times (across remounts), and restore is a whole-tree
  rollback to the captured point (files created or modified afterwards
  are no longer visible in the live tree).
- `delete_snapshot(id)` tombstones the descriptor and republishes the
  snapshot count in one transaction. It frees nothing by itself;
  `reclaim_orphan_blocks()` then frees blocks that are allocated in the
  live bitmap but referenced by neither the live tree, any remaining
  snapshot, nor metadata (snapshot metadata blocks of the deleted
  snapshot and data blocks only it referenced), or returns `Err` without
  mutation on malformed metadata.
- Snapshot operations require v3 with the snapshots feature and a
  writable mount; on v2 they return `"Snapshots require AegisFS v3"`.

## Per-file compression (`set_compressed(name, enable)`) — new in v3

- Whole-file, per-file LZSS-style compression. Physical layout is a plain
  file whose contents are one stream: 12-byte header (`PZ01`, original
  length `u32`, original-content CRC32 `u32`) followed by a flag-byte
  literal/match token stream (4 KiB window, matches ≤18 bytes; the
  compressor uses a bounded 32-candidate hash-chain search and is
  deterministic). Inode flag at `+0x64` (`1` = compressed), stored stream
  length `u32` at `+0x68`, inode generation (low 32 bits) at `+0x6C`
  (stamped on inode creation, covered by the inode CRC).
- Maximum logical size is **1 MiB** (`AFS_COMP_MAX_LOGICAL`); enabling,
  splicing, or truncating beyond it fails. Read-side sanity caps reject
  stored/logical lengths beyond the writer policy caps
  (`AFS_COMP_MAX_STREAM` / `AFS_COMP_MAX_LOGICAL`).
- Transparency: `read_file_at` on a compressed file decompresses the whole
  file and serves the requested range; `write_file_at_owned` on a
  compressed file decompresses, splices the write (including sparse
  extension), and re-stores the whole stream; `truncate_file` re-stores
  the truncated prefix. Header magic, original length vs inode size, exact
  decompressed length, and content CRC are all validated: any mismatch is
  corruption — reads return 0 bytes, writes/truncate return
  `"Corrupt compressed file"`, and no wrong data is ever served.
- Replacement is crash-safe (`publish_replacement`, used by
  enable/disable/splice/truncate/copy): the new physical representation
  is staged into freshly allocated blocks, flushed, and verified by
  read-back, then published — inode pointers/flag/stored-length/size,
  bitmap swap freeing the old blocks, superblock, and any new pointer
  tables — in **one journal transaction** (entry count preflighted;
  ≤4 entries for in-policy streams). The old representation stays fully
  readable until that commit: a crash before it yields the old file
  (staged blocks are free on disk), a crash during it is
  journal-atomic, and recovery therefore produces exactly the old or
  exactly the new file — never intermediate content. Allocation or
  flush failure before publication leaves the old file unchanged.
  Disabling compression uses the same publish with plain contents.
- Compression requires v3 with the compression feature and a writable
  mount (`"Compression requires AegisFS v3"` otherwise).
- Copy (`copy_file_owned`): destination receives the source's logical
  contents; self-copy is a no-op success. A compressed source is
  materialized once (corruption detected before the destination is
  touched) and published atomically as plain; a plain source streams in
  4 KiB chunks (existing compressed destinations are first converted to
  plain), so on failure the destination deterministically holds the
  committed prefix. The source is never modified.
- On v4 volumes, tree-mapped files use flags 2 (plain) / 3 (compressed)
  with the same stream format and publish mechanism
  (`publish_replacement_tree`); legacy-mapped files (flags 0/1, e.g.
  builder-written) remain readable, and compression toggles convert
  them atomically to tree form. Tree-source copies iterate allocated
  runs only, so sparse multi-TiB copies are O(allocated), not O(size).

## Integrity checker (`check_integrity`) — v2 checks plus v3

Read-only (mount-time journal recovery may precede it). Validates everything
in the v2 contract — superblock CRC/version and free-count vs bitmap;
journal header state/CRC/count/targets; all dirents (structure, duplicates,
inode validity); every live inode (type, CRC32 over `0x00..0x7C`,
size-vs-reachable pointers, stale pointers beyond EOF); duplicate block
ownership across direct/single/double levels; bitmap agreement in both
directions; dirent↔inode correspondence — plus, for v3: extension
magic/CRC/feature/active-set/table/alt-range validation, snapshot
count-vs-descriptor consistency, snapshot/live and snapshot/snapshot
metadata aliasing detection, snapshot-referenced blocks counted as
referenced (never orphans), compressed files' physical block counts
derived from stored length **plus full decompression+CRC validation of
every compressed stream**, and inode generation fields. On v4 the
checker additionally validates ext4 geometry, segmented-bitmap
agreement segment-by-segment, tree-mapped inode layouts, and
snapshot/live directory aliasing (see architecture doc §1.6/§6).

Returns `FsckReport` (ok/errors/first_error/counts); it never repairs or
writes.

Corruption handling: mount refuses (typed `Err`) on superblock CRC/version/
geometry failure, journal header CRC failure, invalid COMMITTED
count/targets/duplicates, or payload CRC mismatch. There is no automatic
destructive repair and no salvage mode; `check_integrity` is the diagnostic
surface. Note: inode CRCs on files last written before Phase 1a stamping may
report mismatches until next mutated.

## Limits

V2/V3 volumes: 128 MiB max (32768 blocks, single bitmap block).
V4 volumes: 64 TiB format max (2^34 blocks), 8 TiB file max (2^31
blocks); sparse-mock tested at the boundaries, not on physical media.
All versions: 256 inodes (not raised), single 4 KiB root directory
block, 55-byte paths. Journal ≤7 entries (v2/v3) or ≤63 entries (v4).
Small-journal images may cleanly refuse operations needing more entries
(accepted limitation; builder images use 8 journal blocks = capacity 7
for v2/v3, 64 blocks for v4). Images written by older
kernels remain mountable; very old committed journals with duplicate
targets (never produced by this code) would now be rejected at mount.
v3 adds: ≤16 snapshots, 64 descriptor slots, ≤1 MiB logical size per
compressed file. Note: v3 call chains (truncate → compressed store →
transactional write → journal commit) are deep in debug builds; the boot
stack (`src/boot.s`) and task stacks (`src/kernel/task.rs`) are 256 KiB —
do not shrink them without re-measuring.

## Test coverage (`run_journal_fault_tests`, shell `native test`, case 21/22)

Cases 1–13: journal staging/commit flush failures with replay (1–3);
truncate indirect reclamation + corrupt-pointer refusal (4); empty-copy
F1, duplicate truncate F2, failed-truncate atomicity F3, non-durable
commit rejection (5); retained root/leaf alias rejection + corrupt-dirent
copy rejection (6); metadata read-failure copy rejection (7); executed
valid truncate boundaries 2060→1037→1036→13→12→1→0 with remounts,
full-bitmap equality, full-block readback (8); registered-device flush
syscall ENODEV/success/EIO/EOPNOTSUPP/unregister (9); transactional write
success/failure/exhaustion with op-count measurement (10); integrity
checker healthy + five corruption classes + live rootfs (11); journal
duplicate-target/oversized-count/payload-CRC and superblock version/CRC
mount rejection + IDLE-failure recovery idempotence (12);
retained-duplicate truncate rejection, small-journal clean failure, and
recovery interrupted during replay (13).
Case 14: v2 mount rejects snapshots; in-place `upgrade_to_v3`; snapshot
creation pins blocks against reuse by overwrite/allocation; restore flips
the tree back (verified across remount); delete + reclaim frees the
snapshot's blocks; checker clean throughout.
Case 15: compression enable with readback of multiple blocks; partial
overwrite and sparse byte through the compressed splice path; logical
truncate with prefix/EOF verification; single-byte stream corruption
detected (reads fail, no wrong data) and recovery after repair; disable
compression preserves logical contents with checker clean.
Case 16: write/flush fault sweeps across compression enable and splice
replacement — after every armed failure and remount, contents are
exactly the old or exactly the new logical bytes, checker clean.
Case 17: snapshot immutability — restore, live writes, restore the same
snapshot again, remount, identical point-in-time; delete-after-restore
and restore-after-delete lifecycle.
Case 18: ownership — cross-file shared block, intra-inode duplicate,
and invalid indirect pointer all reject truncate/compress with the
other file byte-intact.
Case 19: copy matrix (plain/compressed × new/existing/self-copy),
corrupt compressed source preserving the destination.
Case 20: compression edges — empty file, incompressible round-trip,
exactly-1 MiB logical round-trip and truncate.
Case 21: v4 capacity boundaries on a sparse mock device — exactly
64 TiB mounts/checks clean, beyond-max geometry rejected, write/read
at the last block of an 8 TiB file, beyond-8 TiB offset rejected.
Case 22: v4 tree sparse semantics — holes read as zeros, mid-file
overwrite, truncate across holes, sparse copy preserves size/holes.
Case 23: v4 snapshot+compression lifecycle — tree-compressed file,
snapshot, splice overwrite, restore twice incl. after remount,
delete+reclaim with live tree intact, checker clean.
Case 24: v4 malformed metadata — ext4 corruption rejects mount,
bogus tree root fails checker and truncate.
Case 25: restore free-space accounting — alloc → snapshot → free →
restore (twice, incl. after remount) keeps ext4 free count identical
to an independent bitmap-derived count (checker-verified).
Case 26: segment-container ownership — clearing a bit in an absent
segment still marks the new segment container allocated; allocator
never reissues it.
Case 27: dense sequential 1024-block file validates/truncates/copies
clean under interval-based validation.
Case 28: two descriptors sharing inode blocks are rejected by the
checker after remount.
Case 29: v4 delete_file frees tree blocks (via chunked truncate);
sparse copy onto an existing destination zeroes holes (no stale
bytes); copy+delete (rename fallback) works.
Case 30: multi-segment snapshot COW — a seg1 block shared
live↔frozen, truncated in live, then restored intact; checker
clean before and after restore.
Case 31: absent-seg0 segment-container self-marking (container
allocated from its own home segment); checker rejects a snapshot
directory aliasing the live root block.
Case 32 (PF-01): malformed tree leaf pointers (journal block,
metadata alias, unallocated in-range block) fail closed on read;
legitimate sparse holes still read as zeros. Plain and compressed
tree readers validate every nonzero leaf (range, not a metadata
block, allocated live) before use.
Case 33 (PF-02): corrupt journal magic and idle-with-entries headers
refuse mount/recovery; all-zero (uninitialized), valid idle, and the
legacy builder idle-header pattern still mount.
Case 34 (PF-03): duplicate snapshot IDs/names and wrapping inode
ranges in the snapshot table refuse mount; create-time duplicate
names are rejected; valid tables mount and list normally. V4 mount
also rejects overlapping core geometry (dir/inode/root/snap-table).
Case 35: cross-inode leaf alias (another file's allocated block)
fails closed on plain reads; legitimate, sparse, and snapshot/COW
reads unaffected. Case 36: intermediate tree pointers aliasing
metadata blocks (root/inode table) fail closed. Case 37: snapshot
generation at `u64::MAX` rejects creation without disturbing
existing snapshots. Read-path ownership uses merged other-inode
reference intervals computed once per read call; only blocks
touched by the read are checked.
Case 38: snapshot COW lifecycle — two generations with in-place
overwrites, append, shallow+deep sparse writes, truncate; each
snapshot restores its exact contents repeatedly, deletion+reclaim
preserves the survivor, checker clean throughout.
Case 39: prune COW — truncating a snapshotted tree to a partial
boundary does not mutate shared pointer pages; restore recovers
all original blocks.
Case 40: legacy table COW — overwriting blocks reached through
the single/double-indirect tables of a snapshotted legacy (v3)
file does not mutate the shared table blocks; restore recovers
the original contents at direct, indirect and double-indirect
positions alike.
Snapshot COW (path-local): `write_tree_file_at` and `tree_prune`
clone any pointer page still referenced by a snapshot's frozen
inode tree (detected via `snapshot_tree_ptrs`) before modifying
it; clones are allocated and published in the same journal
transaction as the parent/inode swing. Freed subtrees only clear
live bitmap bits (frozen copies untouched; allocator masks pinned
blocks). Legacy-mapped files get the same protection on the plain
write path: any single/double-indirect table block still
referenced by a snapshot's frozen inode (detected via
`snapshot_legacy_tables`) is cloned before mutation and published
in the same transaction as the pointer swing.
Write-path cases additionally assert complete bitmap equality after
successful/failed overwrites and checker-clean state after write phases.
All results are RAM-disk/QEMU-simulated; the full native suite passes
24/25 with only the unrelated raw network-telemetry test failing.

## Known limitations

- `write_file_at_owned` atomicity is per-block (committed prefix), not whole-write.
- Duplicate references are rejected by truncate and reported by the checker,
  but a pre-existing duplicate in retained ranges of an untouched file is
  only detected when that file is truncated or checked, not at mount.
- A publish commit that fails after its COMMITTED record is durable is
  completed by journal recovery, so a caller-visible `Err` can accompany
  the new state having landed (old-or-new, never partial — same caveat
  as all journal transactions here).
- Restore is whole-tree (but non-consuming). Images written by the
  pre-remediation code may contain an active set aliased to a snapshot's
  frozen blocks; the new restore un-aliases on next use, but frozen
  content already overwritten through the old aliasing cannot be
  recovered retroactively.
- Destructive operations refuse to run when *any* inode's layout cannot
  be proven valid (conservative ownership proof), even if the target
  file itself is well-formed.
- No in-place v2/v3→v4 volume converter (per-file copy migration only;
  nothing auto-upgrades a disk). Legacy-mapped files on v4 volumes are
  read-only until migrated by copy.
- Boot loader rejects v4 volumes whose journal_start/inode/root exceed
  u32 addressing (kernel mount accepts the full u64 range).
  `scripts/build_uefi_disk.py` materializes the system partition in
  RAM, so multi-TiB boot images are impractical through that path.
- Lock-in remediation (post-verdict adversarial fixes): txn segment
  resolution tracks read-vs-write (COW cannot be skipped by an earlier
  read in the same txn);
  tree-pointer writes validate the existing tree first; truncate
  and reclaim are journal-batched/chunked so multi-segment spans
  fit the 63-entry journal; the v4 checker uses separate live and
  frozen expected sets (live-only for dangling, live+frozen for
  orphan) and checks snapshot L1/L2/L3/segment/inode/root blocks
  against all live metadata and other snapshots.
- V4 checker/validator reference sets are interval-based: memory is
  O(runs + pointer/metadata blocks), not O(referenced blocks). Dense
  sequential files coalesce to O(1) runs; adversarially fragmented
  physical allocation can still grow runs toward the metadata count.
  A fully dense 8 TiB file's pointer-block list alone is ~4.2M entries
  (~33 MiB) — documented bound, not hidden linear-in-data memory.
- No `updater.rs` commit/rollback integration; those remain stubs.
- Physical power-loss behavior on real devices is unproven.
- Rustfmt debt exists in touched files (no sweep applied).
