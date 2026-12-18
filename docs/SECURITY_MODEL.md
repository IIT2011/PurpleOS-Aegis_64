# Purple OS security model — complete reference

Status: current as of 2026-12-16. This is the single map of every trust
boundary in the OS. Format-level detail lives in the linked specs;
this file states what is enforced, where, and what is explicitly not
claimed. **AegisDetect is the sole trust authority** — no other
subsystem (ZYRIX included) verifies signatures or grants capabilities.

## 1. Trust roots

| Anchor | Location | Protects |
|---|---|---|
| Creator RSA-2048 key (modulus embedded in kernel `src/crypto/creator.rs`) | `keys/creator_private_key.pem` (encrypted, never committed); after the 2026-12-17 rotation the current key is git-ignored at `.purpleos-keys/creator_private_key.pem` | kernel image, component manifest, `cmd.dtbase`, `account.conf`, trust policy, APDRV modules, Voidgate manifest/profiles, ZYRIX repo indexes, shell scripts, firmware payloads |
| Publisher Ed25519 keys (one per system app) | `build/applications/*_publisher.pem` private keys stay off-image; public key hex in signed `trust.policy` | each `.apapplication` bundle |

Signature domains are ASCII tags + NUL + payload bytes, e.g.
`PurpleOS/UEFI-KERNEL/v1`, `PurpleOS/COMPONENTS/v1`,
`PurpleOS/APP-TRUST/v1`, `PurpleOS/LOCAL-ACCOUNT/v1`,
`PurpleOS/SHELL-SCRIPT/v1`, `PurpleOS/ZYRIX-REPO/v1`,
`PurpleOS/HTTPS-ROOTS/v1`, `VOIDGATE-PROFILE`. Detached
signatures are 512-char lowercase hex (256-byte RSA signature) unless
stated otherwise.

## 2. Boot chain enforcement

1. UEFI firmware → `AegisX64.efi` (ESP, FAT): optionally Secure-Boot
   verified via firmware `db`.
2. Loader reads `/System/Kernel/kernel.elf` + `kernel.sig` (264 B:
   8 B little-endian `aegis_uefi_entry` + 256 B RSA signature) from the
   AegisFS partition on the same GPT disk; verifies the Creator
   signature **before mapping any ELF segment**. Failure = halt.
3. Kernel requires the disk-backed UEFI handoff (refuses to run when
   loaded any other way). With feature `signed-components`, loader +
   kernel additionally require Secure Boot to be active; development
   images (`--development`) permit it off.
4. AegisDetect then verifies, before desktop/shell start: the signed
   component manifest (`/System/components.manifest`, present or
   required under `signed-components`) and the `cmd.dtbase` signature.
   Failure = halt before external driver loading. Missing optional
   text files (`motd`, docs) never block boot.
5. `path.dtbase` is unsigned **by design**; executables resolved
   through it still need their own signatures.

Test workflow warning: sandboxed/ephemeral-key boot tests patch the
embedded modulus and regenerate `cmd.dtbase`; both must be restored
byte-identically and the ephemeral key deleted afterwards
(`AI_RESUME_AEGISFS_V4.md`). Never commit sandbox artifacts.

## 3. Accounts, PIN, and sudo

- **Account registry** (`src/kernel/accounts.rs`): up to 4 boot-scoped
  profiles (uid/gid/home), loaded from the Creator-signed
  `/System/Configuration/account.conf` (`APACCOUNT1`, verified by
  AegisDetect) or provisioned defaults (`User`/1000). Homes are mode
  `0700`, owned by their profile. Profiles are provisioned at image
  build time (`mkaegisfs_disk --account-profile`); there is no runtime
  account-creation UI.
- **Per-task identity** (`docs/USER_SEPARATION.md`): every task carries
  its own uid/gid/home from spawn/launch; switching the active profile
  affects only new tasks. All VFS/POSIX/IPC checks derive identity
  from the **calling task**, never the global active profile. `/tmp`
  is sticky (owner-only delete/rename). Denials are written to the
  audit ring (`USER_DENIED`, `secaudit`). Verify with `usersep test`.
- **Desktop PIN** (`src/kernel/desktop_lock.rs`, `0x1115`): first boot
  on a fresh volume installs a temporary `1234` PIN and forces
  enrollment (4–12 digits, entered twice). Only a salted
  PBKDF2-HMAC-SHA256 verifier (16 B salt, RDRAND when available, timing
  fallback otherwise) is stored in a root-owned mode-0600 file under
  `/System/Configuration`; the PIN itself is never stored. Wrong-PIN
  attempts are rate-limited (`blocked_until`). **This is a lock screen,
  not disk encryption** — AegisFS volumes are plaintext at rest.
- **sudo**: development kernels may opt into `development-sudo`
  (Terminal prompts for a test password, one invocation at a time;
  protected builds reject the feature). Production elevation is
  capability-based (GUI call gating per app, §5), not setuid.

## 4. Application trust

- Catalog = Creator-signed `trust.policy` (APTRUST1) ∩ installed
  bundle files. A bundle with no policy line is invisible in the
  launcher (this is what hid Terminal until its entry was added).
- Every launch re-verifies the bundle (`verify_application`: Ed25519
  publisher signature, key-id = SHA-256(pubkey), capability ⊂ policy
  ceiling, priority ≤ policy ceiling). Key removal takes effect on
  reboot with an updated signed policy; there is no rollback counter.
- User apps (`/Users/<acct>/A/`, `USERAPPS1` index) install only
  through the verified path (`0x1113`, Purple Files); the historical
  unsigned preinstalled-VLC exception was removed with the VLC
  preinstall (2026-12-15). There are no unsigned exceptions.
- ZYRIX consumes `app_runtime` trust snapshots (`policy_epoch`,
  `trust_snapshot_view`, `classify_package`) and never re-parses
  policy; package *decisions* always come from `verify_application`.

## 5. Capability gating (native + GUI ABIs)

- Linux x86-64 syscalls (203 defined / 202 dispatched / 201 functional):
  `rt_sigreturn` is explicit `-ENOSYS` (no signal frames yet).
- Purple native ABI `0x1000–0x10B4` and GUI ABI `0x1100–0x111F`
  (incl. `0x1113/0x1114` install/remove, `0x1115–0x1117` PIN/profile,
  `0x111a` task control, `0x111d` DNS, `0x111e` HTTPS roots,
  `0x111f` ZYRIX dispatch) are gated per-app by verified capability
  bits. Shell-capability apps (`0x110a/0x110b`) resolve commands only
  through the signed `cmd.dtbase`; privileged `ring0:` targets are
  never resolved through the GUI path (see `AGENTS.md`).
- Native `0x10C0..0x10CF` is the Voidgate control category (native ABI
  maximum is now `SYS_PURPLE_MAX = 0x10CF`), gated by
  `PURPLE_CAP_NET_ADMIN`.
- Ring-3 networking (`purple-net`, `netd`) is granted the bundle
  `NETWORK` capability (0x08 → `PURPLE_CAP_RAW_NET`) only through the
  signed trust policy; the POSIX socket path is gated for Ring-3
  callers the same way. See `docs/USERSPACE_NETWORKING.md`.
- Task control (`0x111a`) is `purple.monitor`-only and same-uid-or-root;
  kill/suspend/resume are additionally identity-checked kernel-side.

## 6. Driver trust

- Every APDRV module and APDRVB bundle is RSA-2048-verified
  (`verify_driver` / bundle signature first, then per-member);
  CRC-32 is corruption detection only, never authenticity.
- ABI negotiation is fail-closed: accepted majors are `0` (legacy
  fixtures), `2` (capabilities + exports) and `3` (metadata descriptor,
  device match tables/handles, IRQ/MSI-X, DMA mapping, signed firmware,
  block vtables, lifecycle ops; built with `drivers-modules/sdk`).
  Unknown majors or capability bits reject the module with a clear
  reason. ABI v3 modules declare capabilities in metadata and are
  additionally checked against the header mask.
- Modules run in Ring 0 with W^X sections: **signing-key custody =
  kernel-code custody**. A signed-but-buggy module can panic the kernel.
- Signed firmware loading verifies `/System/Firmware/<name>` payload +
  Creator RSA signature before handing a heap copy to the module.
- Runtime unload refuses bound modules and is otherwise still
  boot-time-loading-only in practice (no IRQ/DMA quiescing).

## 6.5 Service trust (Voidgate)

Voidgate is the first signed *service*: `/System/Services/Voidgate/`
carries a Creator-signed `manifest.voidgate` (module list, roles, load
order), signed `00-vg-engine.apsvc` modules and Creator-signed
`profiles/*.rules` (domain `VOIDGATE-PROFILE`). The kernel loader
hash-checks every manifest entry, rejects unlisted modules, validates
roles/duplicates/order and enforces the service ABI at registration; a
profile that fails verification is poisoned by name, never silently
replaced. Control syscalls `0x10C0..0x10CD` require
`PURPLE_CAP_NET_ADMIN`. A/B policy slots are hash-chained; an
unchained pair fails closed to the signed desktop profile. Details and
remaining gaps: `docs/VOIDGATE_FIREWALL_DESIGN.md`.

## 7. Network trust

- TLS 1.3 V1 profile is fail-closed (X25519 + ChaCha20-Poly1305-SHA256,
  chains to the signed roots bundle only) — see
  `docs/NETWORKING_AND_TLS.md`. TLS proves the endpoint, never package
  trust.
- ZYRIX online repos are https-only and *configuration grants no trust*:
  repo indexes are Creator-signed metadata, packages still need
  per-bundle verification.

## 7b. Isolation hardening (2026-12-16 audit)

- **CPU protections (K-01/K-05):** CR0.WP + CR4.SMEP/SMAP are enabled
  per-CPU when CPUID leaf 7 reports them (BSP at VMM init, every AP in
  `smp_ap_entry` before `sti`). All user copies funnel through
  `uaccess` STAC/CLAC guards; the Purple dual-mode copy helpers now
  classify by mapping (user-mapped → validated uaccess, supervisor →
  checked raw, unmapped → `-EFAULT`). Interrupt entry sanitizes live
  TF/AC; a ring-0 `#DB` from a leaked TF is resumed, not a panic.
  Kernel text is still identity-mapped RWX huge pages, so WP/SMEP are
  defense-in-depth until text splitting lands (tracked residual).
- **Disclosure (K-02/K-03):** `fb_phys`, PCI BAR apertures, exact
  MEM_METRICS/HEALTH_CHECK, integrity component counts, cross-user
  task info/cap_mask, and global TASK_LIST/SYS_TELEMETRY counts are
  admin-gated or scoped (admin = SYS_ADMIN cap or uid 0; geometry,
  BDF/IDs, trusted verdict, and Linux-parity `sysinfo` RAM/uptime
  stay public). `/proc/tasks` no longer prints CR3. The GUI shell's
  `dmesg` requires SYS_ADMIN/root and `tasks` is same-uid filtered.
  `SYS_MONITOR_SNAPSHOT` requires proven System scope.
- **Serial console (K-06):** the serial shell is the trusted
  physical-console operator model: whoever reaches it is ring-0
  trusted (uid 0 kernel task). It is not reachable from ring 3 except
  through the capability-gated GUI shell path, whose sensitive verbs
  re-check SYS_ADMIN/uid internally. Physical access = full control;
  this is a documented assumption, not a boundary.
- **Drivers (K-04):** see `docs/DRIVER_ABI.md` — declared caps are
  now enforced at import/export resolution (major ≥ 1), service-pool
  (`svc_*`/`vg_*`) imports are rejected for APDRV, and insmod/unload
  require a privileged caller. Signed Ring-0 drivers remain fully
  trusted kernel code (§6).
- **Apps/users:** reserved IDs (`purple.settings`, `purple.files`,
  `purple.monitor`, `zyrix`) require proven System placement in the
  kernel verification path — user-scope copies cannot launch, install,
  or exercise privileged dispatch, and the SYSADMIN manifest bit is
  honored only at System scope (U-01). `execve` of a bare image drops
  both cap_mask and native identity. Per-uid quotas cap live tasks
  (16) and charged user memory (256 MiB summed over the uid's tasks)
  across fork/clone/spawn/mmap/brk/native-heap (U-02). `/Users`
  listings show non-root callers only their own profile and
  `account.conf` is root-only (U-04). Raw-input and POSIX-stdin reads
  are denied while locked; client poll/create are gated while locked,
  queues flush on lock, and runtime window creation restores prior
  focus instead of stealing it (U-03). Task death reclaims owned
  channels/timers/SHM/futex slots (quotas 8/owner on the purple
  registries), blocked tasks honor deferred kills with `-EINTR`, and
  terminated orphans are reaped (K-07). Regression coverage:
  `usersep test` checks 17–22 in addition to 1–16.

## 8. Explicit non-claims

- **DMA isolation is off by default.** The Intel VT-d driver
  (`src/drivers/iommu.rs`) builds an identity domain for enumerated PCI
  functions but second-level translation is only enabled by the opt-in
  `iommu-enforce` build feature, and it stays off until a QEMU run
  proves the full device inventory is covered. Do not describe Purple OS
  as IOMMU-protected against malicious devices today.
- **TPM is a driver, not a trust root.** TPM 1.2/2.0 (TIS/CRB) command
  support exists (`src/drivers/tpm.rs`), but AegisDetect makes no trust
  decision from TPM state: no measured boot, no sealing, no attestation.
  Boot trust remains UEFI Secure Boot + the embedded Creator modulus.
- No disk encryption, no filesystem ACLs beyond per-user home/mode
  checks (`USER_SEPARATION.md` residuals), no hardware root of trust
  beyond UEFI Secure Boot + the embedded Creator modulus.
- Durability evidence is RAM-disk fault injection + QEMU flush
  semantics, not hardware power-loss proof (`AEGISFS_V3_CONTRACT.md`).
- eBPF/io_uring/hypervisor/livepatch cores exist but expose no
  userspace attack surface today (`docs/EXPERIMENTAL_SUBSYSTEMS.md`).
