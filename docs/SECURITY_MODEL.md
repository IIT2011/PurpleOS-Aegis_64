# Purple OS security model — complete reference

Status: current as of 2026-12-16. This is the single map of every trust
boundary in the OS. Format-level detail lives in the linked specs;
this file states what is enforced, where, and what is explicitly not
claimed. **AegisDetect is the sole trust authority** — no other
subsystem (ZYRIX included) verifies signatures or grants capabilities.

## 1. Trust roots

| Anchor | Location | Protects |
|---|---|---|
| Creator RSA-2048 key (modulus embedded in kernel `src/crypto/creator.rs`) | `keys/creator_private_key.pem` (encrypted, never committed) | kernel image, component manifest, `cmd.dtbase`, `account.conf`, trust policy, APDRV modules, ZYRIX repo indexes, shell scripts |
| Publisher Ed25519 keys (one per system app) | `build/applications/*_publisher.pem` private keys stay off-image; public key hex in signed `trust.policy` | each `.apapplication` bundle |

Signature domains are ASCII tags + NUL + payload bytes, e.g.
`PurpleOS/UEFI-KERNEL/v1`, `PurpleOS/COMPONENTS/v1`,
`PurpleOS/APP-TRUST/v1`, `PurpleOS/LOCAL-ACCOUNT/v1`,
`PurpleOS/SHELL-SCRIPT/v1`, `PurpleOS/ZYRIX-REPO/v1`. Detached
signatures are 512-char lowercase hex (256-byte RSA signature) unless
stated otherwise.

## 2. Boot chain enforcement

1. UEFI firmware → `AegisX64.efi` (ESP, FAT): optionally Secure-Boot
   verified via firmware `db`.
2. Loader reads `/System/Kernel/kernel.elf` + `kernel.sig` (264 B:
   8 B little-endian `aegis_uefi_entry` + 256 B RSA signature) from the
   PurpleFS partition on the same GPT disk; verifies the Creator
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
(`AI_RESUME_PURPLEFS_V4.md`). Never commit sandbox artifacts.

## 3. Accounts, PIN, and sudo

- **Account registry** (`src/kernel/accounts.rs`): up to 4 boot-scoped
  profiles (uid/gid/home), loaded from the Creator-signed
  `/System/Configuration/account.conf` (`APACCOUNT1`, verified by
  AegisDetect) or provisioned defaults (`User`/1000). Homes are mode
  `0700`, owned by their profile. Profiles are provisioned at image
  build time (`mkpfs2_disk --account-profile`); there is no runtime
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
  not disk encryption** — PurpleFS volumes are plaintext at rest.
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
- Task control (`0x111a`) is `purple.monitor`-only and same-uid-or-root;
  kill/suspend/resume are additionally identity-checked kernel-side.

## 6. Driver trust

- Every APDRV module and APDRVB bundle is RSA-2048-verified
  (`verify_driver` / bundle signature first, then per-member);
  CRC-32 is corruption detection only, never authenticity.
- ABI major/capability negotiation is fail-closed (unknown major or
  capability bits reject the module with a clear reason).
- Modules run in Ring 0 with W^X sections: **signing-key custody =
  kernel-code custody**. A signed-but-buggy module can panic the kernel.
- Runtime unload refuses bound modules and is otherwise still
  boot-time-loading-only in practice (no IRQ/DMA quiescing).

## 7. Network trust

- TLS 1.3 V1 profile is fail-closed (X25519 + ChaCha20-Poly1305-SHA256,
  chains to the signed roots bundle only) — see
  `docs/NETWORKING_AND_TLS.md`. TLS proves the endpoint, never package
  trust.
- ZYRIX online repos are https-only and *configuration grants no trust*:
  repo indexes are Creator-signed metadata, packages still need
  per-bundle verification.

## 8. Explicit non-claims

- No disk encryption, no filesystem ACLs beyond per-user home/mode
  checks (`USER_SEPARATION.md` residuals), no hardware root of trust
  beyond UEFI Secure Boot + the embedded Creator modulus.
- Durability evidence is RAM-disk fault injection + QEMU flush
  semantics, not hardware power-loss proof (`PURPLEFS_V3_CONTRACT.md`).
- eBPF/io_uring/hypervisor/livepatch cores exist but expose no
  userspace attack surface today (`docs/EXPERIMENTAL_SUBSYSTEMS.md`).
