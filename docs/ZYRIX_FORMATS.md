# ZYRIX on-disk formats and dispatch ABI — reference

Status: current as of 2026-12-16. Code: `src/zyrix/` (pure core +
kernel adapter), feature `zyrix-kernel` (**default on**, `Cargo.toml`).
Design/history: `docs/ZYRIX_PHASE0_DISCOVERY.md` (gap analysis),
`docs/ZYRIX_IMPLEMENTATION_PLAN.md` (phased plan). Trust rules:
`docs/SECURITY_MODEL.md` §4 — AegisDetect stays the sole authority;
ZYRIX never verifies signatures itself.

## 1. Module map (`src/zyrix/`)

| File | Contents |
|---|---|
| `identity.rs` | `PackageId`, semver-ish `Version` with total order |
| `metadata.rs` | **ZMET v1** bundle metadata codec (below) |
| `constraints.rs` | version constraints (`ConstraintOp`, `VersionConstraint`) |
| `resolver.rs` | deterministic solver: install/remove/upgrade/downgrade-reject/replace/repair/orphan planning, conflict explanations |
| `compat.rs` | arch/ABI/kernel-iface/fs-format/caps predicates vs kernel facts |
| `trust.rs` | typed `TrustResult` / `PackageClass` outcomes (decisions consumed, never made) |
| `index.rs` | **ZIDX1** repository index codec (below) |
| `dbgen.rs` | **ZPYDB1** generation DB codec (below) |
| `txn.rs` | pure transaction FSM (below) |
| `abi.rs` | Package Center dispatch request/response ABI v1 (below) |
| `sha256.rs` | self-contained SHA-256 for the pure core |
| `kernel.rs` | kernel adapter (~3k lines): coordinator, artifact store, dispatch, shell verbs, repo fetch |

## 2. ZMET v1 — package metadata (`metadata.rs`)

Canonical, bounded, deterministic binary encoding carried in the
signed `.apapplication` **metadata section**; magic `ZMET1`,
schema v1. Checked arithmetic throughout; hard caps before allocation
(`MAX_METADATA_BYTES = 64 KiB`, deps ≤ 32, conflicts ≤ 16, replaces ≤ 8,
license ≤ 64 B). Fields:

`flags`, `PackageId`, `key_id` (SHA-256 of publisher Ed25519 pubkey —
must equal the bundle manifest key-id, checked by the kernel adapter),
`Version`, `PackageType`, `Arch`, `apexec_abi`, `kernel_iface_min/max`,
`caps_required` (checked against policy ceilings — metadata **never
grants** capabilities), `priority_req`, `deps[]`, `conflicts[]`,
`replaces[]`, `scope_hint`, `min_fs_format` (ZYRIX-managed storage
requires AegisFS v4), `exec_sha256`, `license`, `channel`,
`min_policy_epoch`.

Because ZMET lives inside the Ed25519-signed bundle, metadata is
authentic iff the bundle verifies — but ZYRIX still treats every field
as a *claim* until `app_runtime::classify_package` + policy ceilings
accept it.

## 3. ZIDX1 — repository index (`index.rs`)

Magic `ZIDX1`. A snapshot of available packages: full ZMET metadata
plus artifact digest/size per entry. The index **bytes** are
Creator-signed (domain `PurpleOS/ZYRIX-REPO/v1`, verified by
`aegis_detect::verify_repo_index`); signature verification happens in
AegisDetect, never in ZYRIX. `repos`/`sources.dtbase` configuration
grants no trust by itself — an index that fails signature or digest
checks is rejected whole (stale/replay protection is by signature +
snapshot contents, tested in the sandbox flow).

## 4. ZPYDB1 — installed-state generation DB (`dbgen.rs`)

Magic `ZPYDB1`; caps: ≤ 1 MiB, ≤ 256 installed rows, ≤ 256 ownership
records, ≤ 64 history entries, ≤ 4 high-water marks. A generation is
the durable installed-state record; its **trailer (CRC-32 + SHA-256)
is written last** and a generation is valid only if both verify. The
kernel adapter additionally checks that every referenced blob exists
with the recorded digest before selecting a generation as active
(corrupt newest generation → fall back to the previous valid one).

Rows record: package id/version, publisher `key_id`, artifact
SHA-256/size, trust class, provenance (`ONLINE`/`IMPORTED`/`SEEDED`),
blob slot, user-app slot, ownership (path → package/generation/
digest/shared refs) for drift detection and safe removal.

## 5. On-disk layout (`/System/Zyrix/`, kernel.rs)

Runtime-mutable and **manifest-excluded** (never in
`components.manifest`; self-verifying instead). Staged by
`mkaegisfs_disk` with an empty genesis placeholder:

```
System/Zyrix/
  db000000            ← generation DBs: db%06d (ZPYDB1), newest valid wins
  b%07d               ← content-addressed artifact blobs (SHA-256), deduped
  q%07d               ← quarantine slots (non-launchable by construction)
  i%06d               ← repo index snapshots (ZIDX1 + signature)
  repos               ← online repo config (https only; staged empty)
  sources.dtbase      ← git source repos (staged: SysApps, priority 10)
```

Commit point of a transaction = a fully valid new generation DB
(trailer verifies **and** all referenced blobs verify). No claim of
atomic rename is made beyond what AegisFS journaling proves.

## 6. Transaction FSM (`txn.rs`, pure)

States: `Created → Prepared → Validated → Staged → Durable → Committed
→ Audited`, with `Aborted`, `RolledBack`, `RecoveryRequired`,
`IntegrityFailure` exits. Legal transitions are pinned by host tests;
`is_committed` is true only for `Committed`/`Audited` — `Durable`
alone is **not** committed. Persistence (write ordering, sync
barriers, generation commit, crash reconciliation on init) lives in
the kernel adapter.

## 7. Dispatch ABI (`abi.rs`, syscall `0x111f`)

Native syscall `SYS_ZYRIX_DISPATCH = 0x111f` (routed in
`syscall.rs` for native tasks in the `0x1100..=0x111f` range; the
Package Center GUI bundle is app-id gated). ABI v1, request ≤ 1024 B:

`OP_HELLO=1, OP_LIST=2, OP_INFO=3, OP_PLAN_INSTALL=4, OP_INSTALL=5,
OP_REMOVE=6, OP_UPGRADE=7, OP_UPDATE_CHECK=8, OP_VERIFY=9, OP_REPAIR=10,
OP_ROLLBACK_GEN=11, OP_HISTORY=12, OP_STATUS=13, OP_DOCTOR=14,
OP_QUARANTINE_LIST=15, OP_REPO_REFRESH=16, OP_REPO_LIST=17,
OP_IMPORT_BUNDLE=18, OP_SEARCH=19, OP_APPROVE_SYSTEM=20,
OP_SOURCE_LIST=21, OP_SOURCE_TEST=22, OP_SOURCE_APPS=23,
OP_SOURCE_INSTALL=24`.

Only verbs the coordinator actually implements may be exposed;
the shell `zyrix` verb rides the standard signed `cmd.dtbase` path
(`ring0:zyrix`) and the read-only GUI bridge — privileged console
operations are never resolved through the Ring-3 GUI command path
(`AGENTS.md`).

## 8. Trust coordination surface (`app_runtime.rs`)

ZYRIX consumes decisions, it never re-derives them: `policy_epoch()`
(boot-scoped epoch, bumped on every successful policy (re)load),
`trust_snapshot_view()`, `classify_package()` (classification from
policy + placement only — never from bundle claims), and digest-bound
`verify_application` mapping (`map_bundle_error` → typed
`zyrix::TrustResult`). Revocation = absence from the signed policy
(plus epoch mismatch rejection via `min_policy_epoch`).

## 9. Known limitations

- Downgrades rejected unless policy allows; no atomicity claim beyond
  the generation-commit point above.
- Online fetch is https-only through the kernel TLS client; git
  *sources* are browsed/cloned content, still untrusted until a
  signed bundle lands.
- The Package Center GUI (`zyrix.apapplication`) is future work in the
  applications repo; the kernel dispatch + shell verbs are the live
  surface today.


## In-Bundle Configuration, Vault Preservation & Launcher Sync

- `System/Zyrix/sources.dtbase` seeds `SysApps` (`PurpleOS-Aegis64-SysApps`) as the active public source, with commented entries for the category repos (`Office`, `Browsers`, `Media`, `Development`, `Graphics`, `Internet`, `Games`) to enable once published with signed `.apapplication` releases.
- `zyrix source install` downloads `.apapplication` release assets up to 32 MiB over HTTPS (following redirects).
- On user-scope install/upgrade commit, `execute_plan`:
  1. Extracts any existing `APDATA01` vault from the superseded activation file and carries forward all user keys.
  2. Seeds `zyrix.pkg_id`, `zyrix.installed_version`, `zyrix.installed_gen`, `zyrix.scope`, and `zyrix.configured=1` inside the installed `.apapplication`'s `APDATA01` vault.
  3. Synchronizes `<home>/A/index` (`id=slot\n`) with the committed `ZPYDB1` generation database and calls `app_runtime::refresh_catalog()`.
- Shell command `zyrix data <pkg-id> [list | get <key> | set <key> <value> | del <key>]` inspects and mutates the app's `APDATA01` vault directly inside its single `.apapplication` file.
