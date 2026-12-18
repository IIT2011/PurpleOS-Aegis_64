# ZYRIX Phase 0 — Architecture Discovery (recorded checkpoint)

> **Superseded (2026-12-16):** discovery checkpoint retained as history.
> The kernel implementation has since landed (`src/zyrix/`); formats in
> `docs/ZYRIX_FORMATS.md`, plan status in `docs/ZYRIX_IMPLEMENTATION_PLAN.md`.

Status: **Phase 0 discovery complete. No ZYRIX code implemented yet.**
Constraints in force during discovery: no builds/tests/QEMU (Firefox port in
progress — `Apps Sources/firefox`, `gecko-src`, `sdk/gecko*` excluded and
untouched), read-only inspection plus this document set. Every capability
below is stated as found in the current tree, not as desired.

> **Update 2026-12-14:** still accurate at that date — no ZYRIX code had been implemented
> since discovery. The companion plan (`docs/ZYRIX_IMPLEMENTATION_PLAN.md`)
> carries the updated execution constraint (Gecko build stopped by user
> decision 2026-12-13; ZYRIX Phase 1 awaits prioritization). `Apps Sources/`
> references below are discovery-time paths; application sources now live
> in the sibling applications repository.

## 1. Repository map (relevant parts)

| Area | Location |
|---|---|
| Kernel (single crate `aegis64`, no workspace) | `src/main.rs`, `src/kernel/`, `src/fs/`, `src/net/`, `src/security/`, `src/crypto/`, `src/compositor/`, `src/arch/` |
| UEFI loader (separate binary) | `boot/uefi/{main,system_disk}.rs` |
| Disk image builder (Python, host-side tooling only) | `build/mkaegisfs_disk` |
| Signing/packaging scripts (host-side tooling only) | `scripts/{purpleos-aegis64,package_gui_app.py,build_aegis_efi.py,build_uefi_disk.py,kernel_signing.py,sign_and_stage_apps.sh}` |
| Native GUI apps (separate no_std crates) | `Apps Sources/{Terminal,Purple Files,purple-settings,purple-monitor,VLC}/` |
| GUI SDK | `sdk/gui/{purple_gui.h,purple_gui.ld}`; userspace CRT `sdk/purple_crt/` |
| OS-update stub | `src/kernel/updater.rs` (verify-only; never applies a payload) |

Toolchain truth: stable Rust, `x86_64-unknown-none` + `build-std=[core,alloc,compiler_builtins]`
with `RUSTC_BOOTSTRAP=1` (`.cargo/config.toml`); kernel deps are only
`ed25519-dalek` + `ttf-parser`. The `*.json` target specs at repo root are
unreferenced; aarch64 (`src/arch/aarch64/`) is a non-booting stub.
Only x86_64 is real today.

## 2. Boot sequence and ZYRIX insertion point

`src/main.rs:54-205` (key steps): serial/`aegis_detect::init()` (log-only) →
UEFI magic + disk-kernel check (else `halt_boot`) → CPU/memory/VMM/heap →
GDT/syscalls/PIT/APIC → `task::init()` → SMP → PCI → `storage::init()`
(mounts AegisFS **read-only**) → **`aegis_detect::enforce_boot_policy()`**
(`src/security/aegis_detect.rs:28`: component-manifest verify if present or
`signed-components`; `cmddb::init()` must pass) → `set_read_write(true)` →
`accounts::init()` (signed `/System/Configuration/account.conf`, else default
`User` 1000:1000) → `desktop_lock`/`preferences` → **`app_runtime::init()`**
(`src/kernel/app_runtime.rs:451`: loads `/A/index` user apps, then Creator-signed
`/System/Applications/trust.policy` snapshot; catalog ≤32) → drivers →
compositor → shell (kernel task runs the shell loop).

**ZYRIX insertion point:** a kernel module `src/kernel/zyrix.rs` with `init()`
called immediately after `app_runtime::init()` (needs RW mount + accounts +
policy snapshot already established), before compositor start. No circularity:
AegisDetect never depends on ZYRIX.

## 3. Subsystem inventory: exists / partial / absent

### Exists and reusable
- **Trust authority**: `aegis_detect::verify_application(bytes,id,scope,signers,policy,max)`
  (`src/security/aegis_detect.rs:306-350`) — Ed25519 `verify_strict` over
  domain‖manifest(sig zeroed)‖payload, then id/caps/priority/scope policy,
  then APEXEC parse. Creator-RSA detached signatures via
  `verify_control_file(path,domain,payload)` (`:167-188`). Hand-rolled no_std
  RSA-2048 verify (`src/crypto/rsa.rs`), in-tree SHA-256 (`src/crypto/sha256.rs`),
  single hardcoded Creator modulus (`src/crypto/creator.rs:5-22`).
- **Bundle format**: `.apapplication` APAPP200, 336 B manifest
  (`src/kernel/apapplication.rs:61-136`): id, name, version label, author,
  description text fields; caps (0x1F parse mask), priority, geometry;
  contiguous exec/resources/metadata sections; `key_id=SHA256(pubkey)` @0xF0,
  Ed25519 signature @0x110. Effective grantable envelope today: caps ⊆
  GUI|CONSOLE|SHELL (0x07), priority ≤2 (policy-enforced).
- **Launch/install path**: snapshot→parse→`signer()`→`verify_application`→map
  (`src/kernel/app_runtime.rs:761-920` launch, `:119-256` user install).
  User apps: `<home>/A/%08d.apapplication` slots + `USERAPPS1` index, mode 0600,
  ≤128 apps, 32 launchers. Resolution is user-first, then
  `/System/Applications/<id>.apapplication`.
- **AegisFS v2**: 128 MiB volume max, 256 inodes, **one 4 KiB root directory
  block for the whole volume**, 55-byte full-path limit, metadata redo journal
  (≤7 blocks/tx on v2/v3, 63 on v4, crash recovery on mount, `src/fs/aegisfs_v4.rs` — unified v2/v3/v4 driver).
- **Tasks/IPC**: Ring-3 native GUI tasks (caps fixed at creation; no SYS_ADMIN
  reachable), Ring-0 `task::spawn` workers, POSIX fork/execve (APEX only,
  cap-preserving), pipes/channels/SHM/sockets+SCM_RIGHTS, kernel events.
- **Apps/UI**: launcher catalog + search (hardcoded labels), dock pins,
  Settings (9 pages; Apps page is read-only `ls`), notifications
  (`desktop_services.rs`, 16-entry volatile queue), Purple Files install/remove
  (only holder of `SYS_INSTALL_APP 0x1113`/`SYS_REMOVE_APP 0x1114`).

### Partial / misleadingly named
- `src/kernel/updater.rs`: `stage_and_verify[_signed]`, `commit`/`rollback`
  flip an in-memory enum + 55 B `System/Update/state.dat` (write-only, never
  read back). **No payload is ever stored or applied. Not a rollback mechanism.**
- `/System/Services/` + `/System/Frameworks/`: config-text files only; no
  service loader exists.
- Drivers `.apdrv`: builder-seeded, signature-verified at `insmod`/boot for a
  fixed 9-module bundle; runtime-dropped drivers are not auto-loaded.
- `src/kernel/containers.rs` cgroups: structures exist, enforcement partial
  (`register_task` uncalled, charges only on fork/mmap).
- `fs_registry` capability flags are stale (AegisFS v2 declares no-write/
  no-journal; it is RW+journaled in practice).

### Absent (ZYRIX must build or explicitly gate on)
Service manager/supervisor/init; privileged Ring-3 identity (no setuid, no
cap-grant syscall, `SYS_PURPLE_TASK_SPAWN` unimplemented, bundle SYSADMIN bit
unreachable); headless bundle launch (launch requires GUI bit); runtime
**system-scope** install/remove (system apps are baked into the disk image at
build time only); snapshots/COW/generations/atomic multi-file transactions;
replace-rename; package database/dependency/repo/update-check machinery;
catalog-enumeration syscall (GUI apps cannot list installed apps); authenticated
ZYRIX↔AegisDetect request/response interface; multi-root trust, revocation,
expiry, anti-rollback counters (single Creator RSA root; revocation = re-sign
policy + rebuild image + reboot); streaming TCP/TLS/resume/parallel transfers
(single global TCP session, 4 KiB buffers, IPv4/A-record-only DNS, no TLS
client); compression/serialization crates in target (hand-rolls only); fuzz/
bench infrastructure; working test boot path for most scripts (21 `test_*.py`
use stale `-kernel target/kernel.elf`; only UEFI-disk tests work, and they
require a Creator-signed disk).

## 4. Authority and trust-boundary diagram (as-is)

```
UEFI Secure Boot ──> AegisX64 loader ──RSA-2048(Creator modulus)──> kernel.elf
                          │
kernel boot: enforce_boot_policy() ──> components.manifest (Creator RSA + SHA-256/file)
                          │            cmd.dtbase (Creator RSA inline)   [halt on fail]
                          ▼
app_runtime::init() ──> trust.policy snapshot (Creator RSA, APTRUST1, boot-scoped)
                          │  signer(id,key_id) = exactly one policy line
                          ▼
launch/install ──> Bundle::parse ──> aegis_detect::verify_application()
                          │            Ed25519 sig + caps/priority ceilings + Image::parse
                          ▼
              caps+app_id bound into task NativeContext ──> GUI ABI syscalls
```

Documented exception in current tree (pre-ZYRIX, user-directed): the
preinstalled user copy of VLC (`PREINSTALLED_USER_APP`, `app_runtime.rs:414`)
may launch/install without signer verification when it resolves from
`<home>/A/` (`:786-799`, `:144-171`), and policy failure now yields a
VLC-only catalog (`:442-468`). This **conflicts** with the strict authority
model above and with ZYRIX requirements §44/§47; see gap G-13. ZYRIX must not
extend this pattern; its disposition is a policy decision for the user.

## 5. Filesystem truth that constrains ZYRIX design

- Budgets are global and tiny: 254 usable inodes, one 4 KiB dirent block
  (≈63 long-name or ≈126 short-name entries volume-wide), 128 MiB total.
  Every ZYRIX file (DB generation, blob, journal) spends from this pool;
  preflight counting is mandatory on every transaction.
- Paths ≤55 B; names >23 B cost double dirent space. Keep ZYRIX names short
  (e.g. `System/Zyrix/db000001`, 21 B).
- Journal covers **metadata blocks only**. File data + indirect pointer blocks
  are written in-place **before** the metadata commit; overwriting corrupts old
  content immediately. Single-file metadata ops (create/delete/rename-if-fits/
  mode/owner/size-commit) are crash-atomic; file contents never are.
- No snapshots, no generations, no replace-rename (rename-to-new-name only when
  it fits the existing dirent record).
- Builder seeds everything uid0/gid0/0644; driver enforces nothing; VFS/POSIX
  layers enforce. Kernel-internal `storage::with_fs*` callers bypass checks —
  ZYRIX (in-kernel) must authorize explicitly and use `*_owned` APIs with
  explicit uid/gid/mode.
- Runtime edits to component-manifest-listed files halt the next boot; files
  not listed are unverified at boot. Mutable ZYRIX state must be
  manifest-excluded and self-verifying (precedent: `Users/*/A/*` exclusion,
  `build/mkaegisfs_disk:398-400`).

## 6. Threat model (summary)

Assets: kernel image, trust.policy + Creator root, package DB integrity,
installed system bundles, user app slots, transaction journal, audit evidence.
Actors: malicious/compromised package publisher; compromised mirror/repo;
malicious third-party app (Ring-3, GUI caps only); local user attempting
privilege escalation; tampered offline bundle; post-compromise attacker with
FS write access to user-writable areas.
Key threats → ZYRIX controls (see plan): signature/digest substitution
(AegisDetect verify bound to snapshot+digest), namespace impersonation
(policy-derived classification, never manifest-claimed), TOCTOU on install
(snapshot-then-verify-then-write same bytes), decompression/path-traversal
resource exhaustion (pre-allocation bounds, flat-name validation), partial
activation (generation-DB commit point + hash-validated fallback), rollback to
revoked state (policy epoch + revocation snapshot — **absent today, G-7**),
privilege escalation via GUI app (id-gated dispatch arms; caps never granted
by metadata), audit forgery (local log is tamper-evident at best; no
hardware anchor exists — never claim tamper-proof).

## 7. Gap analysis (blockers, in dependency order)

- G-1 **No service identity**: no service manager, no privileged Ring-3, no
  headless launch. → ZYRIX core must be an in-kernel module; GUI frontend is a
  separately signed bundle. (Adapter A in plan.)
- G-2 **No authenticated verification interface** for a subsystem: `signer()`,
  policy snapshot, `policy_entry` are private to `app_runtime`; no
  digest-bound request/response, freshness, or error fidelity. → new
  `pub(crate)` accessor exposing policy ceilings + typed trust results in
  `aegis_detect`, consumed by ZYRIX in-kernel. Never re-parse policy in ZYRIX.
- G-3 **No system-scope runtime install**: `/System/Applications` is
  image-baked; manifest-listed files immutable at runtime (next-boot halt).
  → system transactions need manifest-excluded store + boot-verify extension,
  or offline re-sign flow. Decide in Phase 2/6.
- G-4 **No atomic multi-file commit / snapshot**: journal is metadata-only,
  ≤7 blocks; data written pre-commit unflushed. → slot-blob + generation-DB
  pattern with hash-validated fallback generations (integrity preserved,
  newest-tx loss possible). True atomicity = AegisFS format work (Phase 6+).
- G-5 **FS budgets** (inodes/dirents/128 MiB/55 B paths): → short names,
  generation retention ≤2–3, GC with reference checks, preflight accounting.
- G-6 **Bundle metadata poverty**: version/author/description parsed then
  dropped; no dependency/ABI/capability-requirement fields. → ZYRIX package
  metadata lives in the bundle *metadata section* (covered by the same Ed25519
  signature), schema-versioned — no new canonical format, no fork.
- G-7 **Single root, no revocation/expiry/anti-rollback**, policy boot-scoped.
  → ZYRIX trust model must represent outcomes typed (Verified/Rejected/
  Revoked/Unknown/Unavailable/Stale…) over today's binary reality, and treat
  "revoked" as policy-line absence until a real revocation format exists.
- G-8 **Network**: single-session TCP exchange, no TLS, no resume, singleton
  locks. → Phase 5 transfer engine is mostly blocked; offline/local repos and
  kernel-mediated fetch are the attainable first slice. Parallel download
  claims are prohibited until TCP is rewritten.
- G-9 **No compression/serialization crates** in target. → pure-Rust
  `flate2(rust_backend)` candidate needs integration proof; canonical package
  payload may initially be uncompressed APEXEC (as today).
- G-10 **Stale test estate**: 21 QEMU scripts boot a nonexistent
  `target/kernel.elf`; working path is signed UEFI disk (Creator key absent
  in dev checkouts; CI replays an ephemeral key). → ZYRIX tests: host-testable
  pure core (VLC-style `cfg_attr` split) + UEFI suite; never fake `-kernel`.
- G-11 **Three divergent staging flows**; on-disk `trust.policy` matches none
  (terminal/stdprobe bundles staged but untrusted → unlaunchable). → pick one
  canonical flow before ZYRIX staging.
- G-12 **UI/kernel mismatch**: Purple Files treats `~/Applications` as user
  apps; kernel registers `<home>/A/`. Its remove affordance targets paths the
  kernel rejects. → align before Package Center builds on it.
- G-13 **VLC unsigned exception** (§4) contradicts strict AegisDetect
  authority and ZYRIX §44/§47. → either formalize as an explicit,
  policy-declared unsigned-user-app class (still not AegisDetect approval) or
  retire it when VLC is properly signed/trusted. ZYRIX must not generalize it.
- G-14 **Observability**: `crypto::audit` exists but verify/launch emit no
  structured events; notifications are volatile/in-memory. → ZYRIX journal is
  its own generation-DB-backed store; claim tamper-evidence only as supported.

## 8. Dependency graph (ZYRIX subsystems → platform)

```
zyrix-core (pure model: identity/version/metadata/resolver/policy/txn FSM)
   ├─> aegis_detect::verify_application + policy accessor (G-2)   [trust]
   ├─> apapplication::Bundle::parse (pre-trust inspection only)   [format]
   ├─> storage::with_fs* + AegisFS *_owned APIs                  [store/txn]
   ├─> accounts::local/profile                                    [per-user scope]
   ├─> task::spawn (Ring-0 worker, optional async)                [execution]
   ├─> net via kernel socket layer (blocked on G-8 for transfer)  [Phase 5]
   └─> sha256 (in-tree) / ed25519-dalek (via AegisDetect only)    [crypto]
zyrix GUI bundle ("zyrix" app id, APTRUST1-authorized)
   └─> app_runtime dispatch arm gated on app_id (new, Phase 9)
host tooling (mkaegisfs_disk / package_gui_app.py / purpleos-aegis64)
   └─> seeds System/Zyrix/* (manifest-excluded DB/blobs), signs policy
```
No circular dependencies: AegisDetect ← ZYRIX (consumer only); resolver never
calls trust code for decisions — it consumes typed trust results produced by
the verification coordinator in-kernel.

## 9. Forced design decisions (evidence, not preference)

1. **In-kernel core + signed GUI frontend.** A Ring-3 ZYRIX "service" cannot
   write `/System`, hold SYS_ADMIN, or launch headless today. The only
   legitimate privileged identity is kernel code (`src/kernel/zyrix.rs`,
   optionally a Ring-0 `task::spawn` worker). The Package Center is a normal
   signed `.apapplication` whose dispatch arm is id-gated like
   `purple.files`/`purple.settings` precedents.
2. **Canonical package = `.apapplication` + ZYRIX metadata section.** No new
   container format; dependencies/ABI/compat metadata ride in the signed
   metadata section under a versioned schema (G-6).
3. **Slot blobs + generation DB files** (`System/Zyrix/bNNNNNNN`,
   `System/Zyrix/dbNNNNNN`) as the transaction/commit substrate; DB size-commit
   with valid trailer+hashes is the commit point; rollback = select previous
   valid generation. Atomicity claims limited accordingly (G-4/G-5).
4. **Typed trust results** over today's binary verify, extensible to
   multi-root/revocation without API break (G-7). Unknown/unavailable ≠ trusted.
5. **Pure core extracted host-testable** (standalone crate, VLC `cfg_attr`
   pattern) so resolver/parser/policy logic gets real unit+fuzz tests without
   QEMU; kernel binds it via path dependency in a later phase.
6. **Deployment location**: service image is part of the kernel (protected by
   existing kernel-signature + component-manifest chain); mutable state under
   `/System/Zyrix/` (manifest-excluded, self-verifying); GUI bundle in
   `/System/Applications/zyrix.apapplication` (core) — no `/System/Core`
   hierarchy exists to adopt, and none will be invented without a layout change.
