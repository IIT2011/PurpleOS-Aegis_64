# PurpleFS v3 — Phase 0 Discovery (verified checkpoint)

> **Superseded (2026-12-16):** v3 (and v4) are implemented and locked in.
> This Phase-0 snapshot is retained as history; the normative format is
> `docs/PURPLEFS_V3_CONTRACT.md`, handoff `AI_RESUME_PURPLEFS_V4.md`.

Status: **Phase 0 complete. No PurpleFS v3 code implemented, nothing built or
tested this round** (standing constraint: Firefox port in progress — no
builds; Gecko/browser files untouched). This document verifies prior claims
against the actual code and records the forced design decisions. Completion
claims for v3: **none** — see §9.

> **Superseded by implementation:** PurpleFS v3 and v4 were subsequently
> implemented in the unified driver (PurpleFS v4 — Locked In) `src/fs/purplefs_v4.rs`
> (née `purplefs_v2.rs`; the `purplefs_v3.rs` stub noted in §2 was deleted).
> Current contract and test evidence: `docs/PURPLEFS_V3_CONTRACT.md`.
> File/line references below are as-found at discovery time.

## 1. Verification of prior discovery claims

| Prior claim | Verdict | Evidence |
|---|---|---|
| 128 MiB / 32768 blocks, 256 inodes, one 4 KiB root-dir block, 55-byte paths | **Confirmed** (caveats below) | mount cap `purplefs_v4.rs` (née `purplefs_v2.rs`; line numbers as-found); consts `:3-20`; path checks `:697-699,794-796,972-974` |
| Journal is metadata-only redo, ≤7 blocks/tx, recovery on every mount | **Confirmed** | `commit_metadata_tx:351-406`, cap `:20,358-365`, recovery `:275-349` called from `mount:150`; storage re-mounts per op (`storage.rs:161-185`) so recovery re-runs constantly |
| Data blocks written in-place **before** metadata commit | **Confirmed** | data `:1105`, single-indirect `:1055`, double `:1081,1092`, pointer-block zeroing `:944` — all before final commit `:1112-1116` |
| "No flush between data writes and COMMITTED" | **Corrected**: a whole-device flush exists at `:391` (after ACTIVE+staged payloads, before COMMITTED header `:393-395`), but it is the *journal staging* flush, not a data-specific step, and the trait default flush is a silent no-op (`block_dev.rs:22-24`) | §5 |
| Inode CRC32 @0x7C builder-written, kernel never maintains/verifies | **Confirmed** | builder `mkpfs2_disk:138-153`; zero hits in driver; UEFI loader *does* enforce (`system_disk.rs:193`) |
| Truncate leaks indirect blocks | **Confirmed** | `truncate_file:1139-1148` frees direct range only; reclaimable only via `delete_file:1251-1287` |
| `copy_file_owned` = one commit per 4 KiB; empty source creates nothing, reports `Ok(0)` | **Confirmed** | `:1163-1182`; VFS move fallback (`vfs.rs:787-796`) can therefore **delete an empty source file and lose it** when rename doesn't fit |
| File creation is two transactions (touch, then write) | **Confirmed** | `:980-988` → commit `:771-774`, then data + commit `:1112-1116`; crash between = visible 0-byte file |
| Rename atomic only if dest absent + fits existing dirent record | **Confirmed** | `move_file:1192-1202`, single-block tx `:1207` |
| No snapshots/generations/refcounts/COW anywhere in FS layer | **Confirmed** | grep `src/fs/` = no matches; bitmap is exclusive-ownership only; `links_count` written once, never maintained |
| Slot+generation precedent (`app_runtime` `/A` slots + index) | **Confirmed as app-level pattern, not an FS mechanism** | `app_runtime.rs:119-287,606-656`; builder seeding `mkpfs2_disk:358-367,397-400` |
| `updater.rs` commit/rollback applies payloads | **Refuted** (already corrected in ZYRIX Phase 0) | `updater.rs:50-183`: RAM verify + 55 B state file, write-only, never read back |

Additional verified limits/gaps found this round:

- Mount validates superblock CRC/version/block-size/journal bounds
  (`purplefs_v4.rs`, née `purplefs_v2.rs:56-152`) but **not** root inode, bitmap consistency, dirents,
  or SB geometry fields (hardcoded blocks 0/1/2–9/10/11 everywhere).
- Read path (`read_file_at:533-635`) does **not** range-check block pointers
  beyond `< total_blocks` — corrupt inodes can read superblock/journal/other
  files' blocks; errors masquerade as EOF (bare `usize` return).
- No preflight journal-capacity check before `write_file_at_owned` writes
  data/pointer blocks — short/absent journal fails the commit *after* writes.
- No persistent last-applied journal sequence (stale COMMITTED replay risk);
  magic mismatch silently ignores journal; CRC corruption fails mount with no
  salvage path. CRC32 is corruption detection, not authentication — a crafted
  journal with recomputed CRCs replays.
- `chown_prefix` commits per-file (non-atomic); free-inode SB field never
  maintained; deleted dirent slots retain oversized `rec_len` (later names can
  exceed the nominal 32/64 B classes); no replace-rename; no symlinks/hardlinks.

## 2. Current v3 state: stub + paper design, zero implementation

- `src/fs/purplefs_v3.rs` (116 lines, **removed 2026-12-13** — unified driver is `src/fs/purplefs_v4.rs`): `mount()` **always errors**
  (`:17-23`, verified); `lookup_path`/`read_file` are a stripped v2 reader
  (block-10 root, 128 B inodes, 12 direct u32 pointers only, no indirect, no
  CRC, no bounds checks). `PFS3_MAGIC` is referenced nowhere. Zero call sites.
- `src/fs/fs_registry.rs:59-69`: v3 registered `active:false`,
  "design-only format; no mount implementation is available". Its
  `probe_filesystem()` (`:209-244`) has **no callers**; actual dispatch is
  hard-wired to v2 in `storage.rs:95`.
- `docs/PURPLEFS_V3_64BIT_ADDRESSING_REVIEW.md` proposes u64 addressing,
  256 B inodes, 64 B CRC16 dirents, multi-block bitmaps, 32 MiB journal ring,
  a separate recovery partition — **none of it implemented anywhere** (its own
  header says planning-only; it even cites stale C filenames).
- `docs/PURPLEFS_DESIGN.md` journal/dir­ent sections have already diverged
  from the kernel format (doc: `PFSJ` magic/6 targets; kernel: `PFS2JRNL`/7).

## 3. Hard format constraints (loader + kernel + builders must move together)

Any format change must simultaneously migrate **all** of: UEFI loader
(`boot/uefi/system_disk.rs`), kernel GPT/storage/mount, live builder
(`build/mkpfs2_disk`), ESP packager (`scripts/build_uefi_disk.py` — note its
dead divergent `format_purplefs_v2:180-298`, never called, silently truncates
names to 23 B and drops indirect pointers; plus a stale third copy in
`scripts/verify_gpt_300m_layout.py:65-182`).

Frozen facts: 512 B sectors, 4096 B blocks, SB at block 0 (CRC over
`0x00..0x80` @0x80), bitmap block 1, inode table blocks 2–9 (256×128 B),
root dir block 10, data from 11, journal must satisfy
`11 ≤ journal_start` and `journal_start + journal_blocks == total_blocks`
(loader-enforced), u32 pointers (direct @0x2C, single @0x5C, double @0x60),
GUID `PURPLE-OS-FS-V20` with **exactly one** such partition (loader) —
kernel accepts GUID **or** SB magic (`gpt.rs:99-102,255`) and mounts only the
first PurpleFS partition, v2 only (`storage.rs:95-103`). Loader additionally
requires version==2, `total_inodes==256`, inode CRC valid, dirent type byte==1,
flat name `System/Kernel/kernel.elf/.sig` (264 B sig) findable in block 10.
Free extension seam: SB bytes ≥0x84 (outside CRC coverage, loader-blind,
preserved by kernel SB updates; prefer ≥0x90 due to label overlap),
`feature_flags @68` (read by nobody), inode reserved bytes (28 B/inode,
loader-CRC-protected so kernel must maintain CRCs to use them).

## 4. Flush/barrier truth (commit-protocol substrate)

Real whole-device flushes exist for ATA (`0xE7`), AHCI (`0xEA`), NVMe (Flush
opcode 0); **USB MSC and SD inherit the trait-default no-op OK**
(`block_dev.rs:22-24`) — a "durable commit" on USB today proves nothing.
Ordering available: synchronous single-outstanding I/O serialized by REGISTRY
+ STORAGE locks, one whole-device barrier per `flush()` call. No FUA/per-range
barriers. The v2 journal protocol (ACTIVE→stage→flush→COMMITTED→flush→
apply→flush→IDLE→flush, `purplefs_v4.rs` (née `purplefs_v2.rs:386-405`)) is the correct template and
is sector-atomicity-dependent (commit-critical fields live in sector 0).
AHCI/NVMe latch `healthy=false` forever on first fatal error (no reset path);
the `i32` device API cannot express short transfers — partial writes persist
despite returning error, which the current data path turns into torn files.

## 5. Boot/recovery integration constraints

- Kernel boot: `storage::init()` (first mount + embedded journal recovery,
  still RO) → `enforce_boot_policy()` → RW flip → accounts provisioning
  (first writes) → prefs/app_runtime (`main.rs:136-155`). Recovery **must**
  complete inside/before the first successful mount in `storage::init`'s
  candidate loop, before AegisDetect hashes anything and before accounts
  writes anything. Pre-mount recovery cannot use `with_fs`/VFS (they need a
  mounted volume and deadlock if nested); it must work on
  `&mut dyn BlockDevice` + partition bounds via `with_dev`.
- **Loader runs first and cannot recover**: read-only BlockIo, no journal
  awareness. A crash leaving COMMITTED-unreplayed metadata means the next
  boot's loader reads torn/stale inodes/dirents — best case RSA kernel check
  fails and boot halts before the kernel (which could replay) ever runs.
  Any v3 design must either (a) guarantee boot-critical files
  (`System/Kernel/*`) are never in COMMITTED-unreplayed state across reboot,
  (b) port replay into the loader, or (c) A/B boot slots. This is the single
  hardest integration constraint and decides the format approach (§7).
- Mount currently runs journal recovery even on RO mounts (raw writes bypass
  the RO flag) — deliberate semantics must be chosen and logged for v3.
- Error collapse: corruption, recovery failure, and not-mounted all become
  `None`/generic messages above `storage.rs`; v3 needs typed failure states.

## 6. Existing tests (truth)

- `src/fs/`: **zero** `#[cfg(test)]` tests (verified by grep).
- In-kernel `run_journal_fault_tests` (`purplefs_v4.rs`, née `purplefs_v2.rs:1432-1556`, shell
  `native test`): FaultRamDisk with single write/flush failure injection,
  **instantly-durable RAM** (no volatile-cache/torn-write model). Covers 3
  hand-picked faults on `touch` only (write#2, write#5→replay, flush#3) plus
  header-CRC corruption. No faults during recovery, no data-phase faults on
  `write_file`, no delete/truncate/move faults, no read faults.
- QEMU scripts: most use stale `-kernel target/kernel.elf`, which contradicts
  the current kernel (requires UEFI loader handoff magic, `main.rs:73-79`);
  the working path is the signed UEFI disk (Creator key required; CI mints an
  ephemeral one). No script power-cuts mid-transaction, corrupts structures,
  or reverts an image — "persistence" proofs are all clean-exit + sync.

## 7. Forced design decision: what "v3" can attainably mean

**Option A — v2-superset engine ("v3" features on the v2.1 layout).**
Keep sig/version/geometry/GUID/root-10/u32 pointers (loader untouched,
existing images mount unmodified). Add: SB-extension block pointer +
generation counter + feature bit (SB ≥0x90, own CRC), refcount/pinned-block
sidecar in the data pool, COW interposed in the v2 write path (data +
pointer blocks), inode generation in reserved bytes **with** kernel inode-CRC
maintenance, journal-capacity preflight before any data write, enlarged/
redesigned journal only behind the feature gate (loader-compatible since it
never reads journal contents, but old kernels must be refused RW mounts on
such volumes), snapshot = frozen metadata copies (bitmap+inode table+root
dir ≈10 blocks) + pinned shared blocks, restore via generation flip.
Known hard sub-problem: restore touches 10 metadata blocks > 7-entry journal
cap → requires (journal redesign) or (generation-pointer indirection, which
needs loader upgrade) or (file-level restore with flip-gated visibility).
Old-kernel COW ignorance is the residual risk (feature bit gates cooperative
kernels only).

**Option B — doc-faithful new format** (256 B inodes, u64 pointers, moved SB,
backup SB, hierarchical dirs, ≥GiB partitions, recovery partition).
Requires simultaneous loader + kernel + both builders migration with
dual-read, GPT/dispatch rework, and a new VFS hierarchy model — a multi-phase
format project, not an incremental step. The 64-bit addressing solves a
>128 MiB problem no current builder exercises.

**Recommendation (Phase 1 decision, needs user sign-off):** Option A,
honestly labelled (e.g. "PurpleFS v3 engine, layout revision 2.1 + PFS3
feature bit"), with Option B deferred as its own project. Presenting A as a
clean-break format, or B as attainable in one increment, would both be false.

## 8. Implementation plan (phases, gated on the no-build freeze)

| Phase | Slice | Exit evidence |
|---|---|---|
| 1 Correctness | Fix Claim-5/7 defects on v2: truncate indirect freeing, copy semantics (create-on-empty, short-copy error), read-path pointer range validation, preflight journal capacity, inode CRC maintenance, typed FS errors replacing `&'static str`/bare-`usize` EOF ambiguity, flush-capability mount gate (USB/SD fail-closed for RW) | In-kernel fault tests extended per-op; host harness for pure validation logic |
| 2 Integrity | Mount-time root/bitmap/dir validation, SB free-count reconciliation, dirent validation (dup names, rec_len), journal sequence persistence + duplicate-target rejection, salvage read-only mode instead of mount-fail | Corruption-matrix tests (each structure flipped → typed refusal/salvage, never panic/hang) |
| 3 Transactions | Single-transaction staged commit API (data+pointer+metadata blocks through the journal, flush between stages), `Created→Prepared→Validated→Durable→Committed` + failure states, commit-point = flush+publish protocol of §4 | Fault injection at **every** write/flush boundary incl. during recovery; volatile-cache disk model (flush-gated visibility, torn sectors) |
| 4 Generations | Volume generation counter (SB-ext), per-inode generation, generation-DB-style commit records for non-FS state (ZYRIX coordination), rollback = select previous validated generation | Interrupted-tx tests converge to old-or-new, never torn |
| 5 Snapshots | Refcount sidecar + COW in write/delete/truncate paths, snapshot create (metadata copies + pin + flip), enumerate/status/delete with protected anchors, restore (per §7 journal solution) | Snapshot-immutability property tests: live writes never alter pinned snapshot bytes |
| 6 Recovery engine | Pre-mount recovery in `storage::init` candidate loop: generation/snapshot discovery, validation, selection (newest *fully validated*, never newest-corrupt), rollback/restore/resume, read-only salvage, typed failure states, idempotent re-entry | Crash-during-recovery tests; corrupt-newest-generation falls back correctly |
| 7 Boot integration | Loader strategy per §5 decision (guarantee/replay/A-B), AegisDetect ordering, ZYRIX generation co-validation (explicit reconciliation, no cross-subsystem atomicity claim) | UEFI QEMU: crash → reboot → loader passes → recovered FS mounts → hashes verify |
| 8 GC | Transactional refcount GC (snapshot/generation-aware, anchor-protected, insufficient-space explicit) | GC-under-fault tests; referenced blocks never reclaimed |
| 9 Security | Adversarial metadata fuzzing (host harness), snapshot substitution/rollback-auth tests, audit events into existing audit ring | Fuzz runs with bounded seeds logged; no panic/OOB |
| 10–12 | QEMU integration suite (UEFI path, power-cut image harness), perf measurements (real numbers only), docs (format spec v3.0, guarantees/limits, recovery procedure) | Final report per master prompt, stubs listed honestly |

Crash-point enumeration (Part VIII) is mandatory Phase 3 test design input:
before prepare / during data stage / during data flush / during generation
build / during validation / before publish / during publish / after publish
pre-flush / after commit pre-notify / during snapshot create+delete / during
rollback / during recovery / during GC — each with expected on-disk state,
recovery behavior, committed-or-not, mountability.

## 9. Acceptance status

Core ops function (v2, with §1 defects) · metadata validation **partial** ·
verified durable transaction protocol **not yet** (data phase unjournalled) ·
generations **absent** · snapshots **absent** · rollback **absent** (journal
replay of one metadata tx is not generation rollback) · recovery without
mount **absent** (recovery is mount-embedded; superblock corruption blocks it) ·
GC **absent** · crash-injection **3 cases on RAM disk only** · QEMU integration
**stale scripts; UEFI path needs Creator key** · format migration **undesigned
in code**. Nothing in this list is claimed complete.
