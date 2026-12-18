# ZYRIX Implementation Plan (phased, evidence-gated)

> **Status update (2026-12-16): the kernel implementation has landed.**
> Phases 1–8 are implemented in `src/zyrix/` (identity, ZMET metadata,
> trust coordination, resolver, ZIDX1 index codec, artifact store,
> transaction FSM, ZPYDB1 generations) behind the default-on
> `zyrix-kernel` feature, dispatched via `SYS_ZYRIX_DISPATCH (0x111f)`.
> Formats/ABI: `docs/ZYRIX_FORMATS.md`. Remaining: Package Center GUI
> (applications repo), Creator-signed end-to-end install flows in QEMU,
> broader failure injection. The plan below is retained as the record;
> phase rows now read as history where marked done.

Companion: `docs/ZYRIX_PHASE0_DISCOVERY.md` (gap analysis G-1…G-14).
Rules inherited from the master prompt, non-negotiable: no fake success, no
mock-as-real, no atomicity/rollback claims beyond what AegisFS proves, no
security weakening for speed/features, AegisDetect remains sole trust
authority, every feature ships with tests + documented limitations or is
reported blocked with the exact missing OS capability.

**Execution constraint (updated 2026-12-14):** the Gecko port build that
originally gated this plan is stopped by user decision (frozen at the FT2
wall since 2026-12-13, canonical tree in the applications repo), so the
blanket no-builds constraint no longer applies. The status block above
supersedes this paragraph: Phases 1–8 have since landed in `src/zyrix/`;
the phase table below is retained as the plan record, and only the
remaining items listed above are still open.

## Phase map (master prompt phases → attainable slices)

| Phase | Scope | Entry gate | Exit evidence |
|---|---|---|---|
| 0 Discovery | Repo/subsystem/API inventory, threat model, authority diagram, gaps | — | `ZYRIX_PHASE0_DISCOVERY.md` (done) |
| 1 Core model | Pure `zyrix-core` crate: PackageId, Version (semver-ish, total order), metadata schema (bundle metadata section), constraint types, canonical encoding + CRC/hash binding, JSON-less bounded binary/text parsers with resource caps | Owner go-ahead | Host unit tests (VLC-style `cfg_attr` std/no_std split) for identity/version/parser invariants; fuzz targets compile |
| 2 Trust foundation | `pub(crate)` policy accessor in `app_runtime`/`aegis_detect` (signer ceilings, typed `TrustResult`), digest-bound verify request/response in-kernel, revocation-as-policy-absence model, evidence records | Phase 1 | Kernel `cargo check`; security unit tests (wrong publisher, digest mismatch, duplicate policy line) host-side where pure |
| 3 Resolver | Deterministic constraint solver over installed+repo snapshots: install/remove/upgrade/downgrade(reject unless policy)/replace/repair/orphan-prune planning, conflict explanations with chains, compatibility predicates (arch/ABI/caps/priority/kernel iface versions) | Phase 1–2 types |pure-core tests: satisfiable/unsatisfiable graphs, cycles, diamonds, pinning, deterministic tie-break fixtures |
| 4 Artifact store | `System/Zyrix/bNNNNNNN` content-addressed blobs (SHA-256), reference tracking vs retained DB generations, dedup, GC with preflight inode/dirent/block accounting | Phase 2 | In-kernel store ops behind dispatch arm; corruption-detection tests (flip byte → hash mismatch → generation fallback) |
| 5 Transfer/repos | Signed repo index format (Creator/policy-signed snapshot, expiry field handled as *policy* until crypto epoch exists), local/offline repos first; network fetch only via existing kernel exchange (no parallel/TLS claims, G-8) | Phase 4 + G-8 decision | Offline import/verify/install E2E on UEFI QEMU; stale/replay index rejected in tests |
| 6 Transactions | FSM (Created→…→Committed/RolledBack/RecoveryRequired) persisted as generation DB files; commit point = valid DB generation trailer; crash-recovery reconciliation on init; idempotent re-entry | Phase 4 | Failure-injection tests at each phase boundary asserting consistent state, never false Committed |
| 7 Ownership/lifecycle | Ownership records in DB generations (path→{pkg,generation,sha256,shared refs}), drift detection vs FS reality, typed lifecycle actions (no shell hooks), safe removal + orphan rules (§70–72 of master prompt) | Phase 6 | Shared-file removal test; drift/quarantine-trigger test |
| 8 `.apapplication` protection | Classification from policy (core/security/boot/privileged/user), launch-time verify already exists — ZYRIX adds registry reconciliation, quarantine store (`System/Zyrix/q…` slots, non-launchable by construction), restricted-mode gating of mutating APIs keyed off AegisDetect state | Phase 6–7 | Quarantine E2E: tampered system bundle detected, recorded, unlaunchable, unrelated apps unaffected |
| 9 CLI + Package Center | Kernel dispatch arm gated on signed `zyrix` app id; `zyrix` GUI bundle (search/list/info/install/remove/verify/rollback/history/policy/status/doctor/diagnose… — only implemented verbs); Settings Apps page + launcher appearance/dock entries; notifications via 0x1110 | Phase 6–8 | UEFI QEMU flow: install→launch→remove a real signed package via GUI+CLI paths |
| 10 Offline/extensions | Offline bundle collection (signed metadata + artifacts), import/export without activation; plugin interface designed-but-gated (no loading until sandbox exists — report as designed-not-implemented until then) | Phase 5,9 | Offline E2E with freshness explicitly reported stale/unknown, never faked |
| 11 Certification/hardening | Fuzz parsers/resolver (host), failure injection, compat matrix (x86_64 only today), benchmarks on host core + in-guest smoke timings (measured, never invented) | Phases 1–10 | Test report with pass/fail/skip counts, no omitted failures |
| 12 E2E verification | Full flows on signed UEFI disk; final report per master prompt Part XXI | All above | Honest completion matrix (implemented-tested / partial / blocked / designed) |

Part XXIII (Pure-Rust system-core deployment) mapping: all first-party code
Rust (host Python builders remain *tooling*, not ZYRIX components — stated
openly, not disguised); production service = in-kernel module (kernel-signature
protected) + `/System/Applications/zyrix.apapplication` GUI; state under
`/System/Zyrix/`; startup after AegisDetect+`app_runtime` (Phase 0 §2);
self-update = generation-DB transaction verified by AegisDetect, never
self-approved, never in-place overwrite; operational modes
(Initializing/TrustPending/Operational/Restricted/Recovery/Degraded/Shutdown)
gate dispatch arms (mutating verbs unavailable outside Operational;
diagnostics read-only elsewhere).

## First buildable slice (start order, when prioritized)

1. `sdk/zyrix-core/` standalone crate (no_std-compatible, host-testable):
   `PackageId`/`Version`/`Metadata` (bundle-metadata schema v1: deps,
   abi/kernel requirements, caps-above-bundle, license, hashes),
   canonical encode/decode with hard caps, `TrustResult` types, resolver
   with deterministic planning + conflict explanations, transaction FSM
   (pure transitions). No FS/network/trust calls — pure logic only.
2. Host tests for all of the above (the unittest/fuzz base; mirrors VLC crate).
3. Kernel binding: `src/kernel/zyrix.rs` (init after `app_runtime::init`),
   `pub(crate)` policy accessor (G-2), generation-DB store on AegisFS
   `*_owned` APIs inside single `with_fs` transactions, dispatch arm gated
   on `app_id=="zyrix"`.
4. Host staging: seed `System/Zyrix/*` via `mkaegisfs_disk` (manifest-excluded),
   reconcile the single canonical trust-policy flow (G-11) and Purple Files
   `/A` mismatch (G-12) as prerequisites, not afterthoughts.
5. Package Center GUI app (future app in the applications repository, `applications/zyrix/` — application sources never belong in this repo; see `docs/APP_REPOSITORY_SEPARATION.md`), signed and staged like
   other system apps; launcher appearance entry.

Explicitly **not** in the first slice: network transfer engine (G-8),
multi-root/revocation formats (G-7 — typed results only), snapshots/atomic
rename (G-4 — generation fallback semantics only, honestly labelled),
plugins (designed, gated off), self-update activation (until transaction
engine + recovery are proven), aarch64 (stub today).

## Open decisions needed from the user (blockers, not details)

1. **VLC unsigned exception (G-13):** keep as a documented policy class, or
   retire once VLC has a matching trusted publisher? ZYRIX design assumes it
   is *not* generalized either way.
2. **System-scope runtime install (G-3):** manifest-excluded self-verifying
   store (runtime-updatable core apps) vs rebuild-image-only updates.
3. **Transfer scope (G-8):** offline/local-first (attainable) vs funding the
   TCP/TLS rewrite as a prerequisite phase.
4. **Package Center identity:** app id `zyrix` (assumed above) vs
   `purple.packagecenter`; dock/launcher placement.

## Acceptance gates (never waive silently)

Per phase: pure-core host tests green; kernel `cargo check` (and build); security tests for every rejection path introduced; failure
injection at new transaction boundaries; final `git diff` review showing no
Firefox/Gecko or unrelated changes. Anything untestable in this environment
(Creator-key signing, UEFI boot) is reported as such — never simulated.
