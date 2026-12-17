# Application format — `.apapplication` and APEXEC

Canonical spec: `docs/APAPPLICATION_SPECIFICATION.md` +
`docs/APEXEC_FORMAT_SPECIFICATION.md` in PurpleOS-Aegis_64; summary in
this repo's `application-format/specification/README.md`. This page is
the developer-facing view.

## Bundle layout (APAPP200 v2)

```
0x000  magic "APAPP200"          0x0C0  capabilities u32
0x008  version u32 = 2           0x0C4  priority u32 (1..=3)
0x00C  manifest size = 336       0x0C8  width/height u32
0x010  app id (32 B)             0x0D0  executable off/size
0x030  display name (32 B)       0x0D8  resources off/size
0x050  version label (16 B)      0x0E0  exec type u32 (0 native / 1 linux)
0x060  author label (32 B)       0x0E4  compat word u32 (see below)
                                 0x0E8  metadata off/size
0x080  description (64 B)        0x0F0  key id (32 B) = SHA256(pubkey)
                                  0x110  Ed25519 signature (64 B)
336    executable ‖ resources‖ ‖ metadata‖   (contiguous, no trailing bytes)
```

Text fields: UTF-8 + NUL + zero padding, no control chars. App id: ≤21
bytes in practice (PurpleFS path limit), lowercase dotted segments.
Filename must be `<id>.apapplication`.

`0x0E0`/`0x0E4` are reserved and must be zero; nonzero values are rejected
by the parser (the former Linux execution declaration is retired).

Packaging:

```sh
python3 scripts/package_gui_app.py pack app.elf out/<id>.apapplication \
  --id <id> --name Name --version 1.0.0 --key key.pem --width 800 --height 600
```

## Signing (exactly what the kernel verifies)

Pure Ed25519 over:
`"PurpleOS/APAPPLICATION/v2\0" ‖ bundle[0..272] ‖ 64 zero bytes ‖ bundle[336..]`.
`aegis package` builds precisely this message; `aegis inspect --pubkey`
verifies it offline. On-target, AegisDetect additionally binds the key
id to the Creator-signed `APTRUST1` policy (per-app caps/priority
ceilings) — an offline-valid signature without policy enrollment does
not load.

## Sections

- **Executable**: an APEXEC image (converted from your static ELF by the
  kernel's `package_gui_app.py` — segment tables, W^X kinds, entry
  point, stack size, CRC of payload). ABI v1 images and ABI v2
  Linux-stack images exist; the SDK targets v1 via `purple_gui.ld`.
- **Resources / metadata**: opaque signed bytes mapped read-only to the
  owning task (startup record pointers). Ship fonts/assets here; put
  future ZYRIX metadata here once that schema is published. They confer
  no capabilities.

## Capabilities (requested ≠ granted)

`0x01` CONSOLE · `0x02` GUI · `0x04` SHELL/STORAGE (same bit, two names
upstream) · `0x08` NETWORK · `0x10` SYSADMIN. Parser mask `0x1F`;
today's grantable envelope is caps ⊆ `0x07`, priority ≤ 2, enforced by
signer policy. `aegis check` warns when you exceed it.

## `app.toml` vs bundle manifest

`app.toml` is authoring-time only (id, version, caps, geometry, stack,
reserved `[zyrix]`). Packaging projects it into the fixed header. Never
put secrets in `app.toml`; the author field is a display label, not
identity — identity is the signing key + policy.

## Inspection

`aegis inspect` shows id/name/version/caps/priority/geometry, key id,
SHA-256 digests per section, and optionally verifies the signature.
Malformed bundles (bad magic/version, gaps, trailing bytes, unknown caps,
control chars, entrypoint-sized sections missing) are rejected with the
same distinctions the kernel parser makes.
