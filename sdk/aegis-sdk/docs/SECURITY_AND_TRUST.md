# Security and trust — who decides what

## Authority chain

UEFI Secure Boot → AegisX64 loader (Creator RSA-2048 verifies
`kernel.elf`) → kernel boot policy (AegisDetect) → per-bundle/per-module
verification at install/launch/load. **AegisDetect in the kernel is the
sole trust authority.** The SDK mirrors format and signature *checks*
offline for developer feedback; it grants nothing.

## Applications (`.apapplication`)

- Signature: Ed25519 over the canonical message (see
  `APPLICATION_FORMAT.md`); key id = SHA-256(pubkey) must match the
  selected key exactly.
- Policy: Creator-signed `APTRUST1` lines pin app-id → pubkey → caps
  ceiling (hex) → priority ceiling. Boot-scoped snapshot; revocation =
  remove line, re-sign policy, rebuild image, reboot. Single root, no
  expiry/multi-root/hardware anti-rollback today — do not claim more.
- Manifest requests ≠ grants. Effective envelope today: caps ⊆ 0x07,
  priority ≤ 2, system-scope rules in-kernel. Capability increases
  across updates require the same authorization as initial grants.
- Catalog metadata (`manifests/…/catalog.toml`, `aegis zyrix catalog`)
  is discovery data. It is never a substitute for verification, and a
  `stable` catalog status without an owner-signed bundle is refused by
  the SDK tooling.

## Drivers (`.apdrv`)

- RSA-2048 signature trailer verified by AegisDetect (`verify_driver`)
  before CRC/section checks are trusted. Unsigned fixtures are
  inspection-only. Keep the Creator key outside repos/CI; the SDK has
  no test-trust mode and will not add one that silently weakens this.

## SDK-side rules (enforced in tooling)

- Fail closed: malformed bundles/modules, unknown caps bits, ABI
  mismatches, and signature failures are errors with distinct messages;
  nothing falls back to "probably fine".
- Dev keys (`aegis package --dev-key`, `ap-pack keygen`) are labelled
  development-only at runtime and produce bundles the production kernel
  will reject. They never sign `stable` artifacts.
- Release signing is manual and owner-held (`$APPS_SIGNING_KEY_PEM`
  secret in the prepared release workflow; local signing with owner
  keys outside CI is equivalent). CI jobs hold no signing secrets.
- No privilege escalation paths: install/remove/profile/monitor
  syscalls are kernel-gated to specific app ids; the SDK exposes no
  wrapper that pretends otherwise. No undocumented syscalls are used.
- Dependencies are lockfile-pinned (`Cargo.lock`); audit before
  releases. Treat build scripts, packer inputs, and bundle bytes as
  untrusted input — parsers reject control chars, overlaps, trailing
  bytes, overflow, and oversize inputs. Never weaken a check to make a
  fixture pass; fix the fixture.

## Reporting

Security reports follow the repository `SECURITY.md` (private,
owner-coordinated). Do not open public issues for vulnerabilities.
