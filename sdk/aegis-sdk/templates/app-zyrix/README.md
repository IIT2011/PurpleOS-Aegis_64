# ZYRIX package project template

A UI application (same runtime shape as the `app-ui` template) plus the
packaging-side pieces a developer controls today:

- `app.toml` with a reserved `[zyrix]` table declaring intent
  (minimum ABI/kernel, license, dependencies). The schema is owned by
  the kernel-side ZYRIX effort; the SDK checks container syntax only.
- A catalog-entry workflow: after producing a bundle, emit its catalog
  entry for `manifests/applications/catalog.toml`.

## Build, validate, package

```sh
bash build.sh
aegis check .
aegis zyrix check-manifest app.toml
aegis package --app . --apexec <APEXEC> --dev-key --out {{APP_ID}}.apapplication
aegis zyrix catalog {{APP_ID}}.apapplication --status unreleased >> /tmp/catalog-entry.toml
aegis zyrix validate
```

(Adjust the last command if you keep a project-local catalog via
`--catalog <path>`; by default it validates the SDK catalog.)

## What ZYRIX means here — and what it does not

- ZYRIX will own package discovery, dependency resolution, installation
  transactions, activation, updates, and rollback **on-target**.
- This template/repository does **not** implement any of that: no
  resolver, no installer, no package database exists in the SDK.
- Catalog metadata is discovery data only. Authenticity always comes
  from the bundle's Ed25519 signature verified by kernel AegisDetect
  against the Creator-signed trust policy — never from the catalog.
- `--status stable` catalog entries require `--confirm-signed` and an
  owner-signed bundle; the SDK refuses to fabricate them.

## Expected output

Build produces the freestanding ELF; `aegis zyrix catalog` prints one
`[[application]]` TOML entry with the bundle's real SHA-256 and key id.
On-target behaviour is identical to the `app-ui` template.
