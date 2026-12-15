# Glossary

- **ABI (Application Binary Interface)** — the contract between an app
  and the OS: calling convention, syscall numbers, record layouts,
  entrypoint rules. GUI ABI v1 is the native app contract here.
- **AegisDetect** — the kernel's security/trust authority: verifies boot
  components, `.apapplication` bundles, and `.apdrv` modules against
  Creator-signed policy. Nothing loads without it.
- **APAPP200** — the `.apapplication` bundle format version (336-byte
  signed manifest + APEXEC/resources/metadata sections).
- **APDRV** — the native kernel-module package format (`.apdrv`,
  APDRV100 v3) for loadable drivers.
- **APEXEC** — the executable image inside a bundle (converted from a
  static ELF: segments, entry, stack); also the execve format for
  POSIX guests.
- **App id** — canonical bundle identity, e.g. `purple.files`
  (lowercase dotted segments, ≤21 bytes). Filename = `<id>.apapplication`.
- **Caps / capabilities** — bundle-requested privilege bits (CONSOLE,
  GUI, SHELL/STORAGE bit 0x04, NETWORK, SYSADMIN). Requests are
  granted—or denied—by kernel policy, never self-declared.
- **Catalog** — `manifests/applications/catalog.toml`: discovery
  metadata about apps. Not a trust root.
- **Compositor** — kernel-owned framebuffer/window manager; apps
  present copied frames into task-owned window handles.
- **Driver ABI major** — APDRV header `reserved` low 16 bits: 0 =
  legacy fixture ABI, 2 = current. High 16 bits = capability mask.
- **Kernel symbol table (`ksym`)** — named kernel exports APDRV
  modules import; unresolved imports fail load closed.
- **Linker script (`purple_gui.ld`)** — lays out a freestanding app at
  its user base address with RX/R/RW segments.
- **Manifest** — two different things: `app.toml` (source-side,
  per-app, in this repo) and the 336-byte bundle header it projects
  into at packaging time. Only the latter is signed/on-disk.
- **Package** — loosely, a distributable unit. For apps: a signed
  `.apapplication`. For drivers: a signed `.apdrv`. ZYRIX (kernel-side,
  in progress) will manage *simple* package metadata/installation;
  formats themselves do not change.
- **PurpleFS** — the OS filesystem (v2 on current images; small volume,
  short paths — hence the 21-byte app-id ceiling).
- **Relocation** — loader-side patching of module/app addresses
  (APDRV reloc table; APEXEC segment placement). No dynamic linker.
- **SDK** — this kit: libraries (`apapplication`, `apdrv`,
  `purple-application-api`), the `aegis` CLI, templates, and docs.
- **Signature trailer (APDRV)** — last 512 ASCII hex bytes: RSA-2048
  signature over the payload. Presence ≠ authenticity until AegisDetect
  verifies it.
- **Trust policy (`APTRUST1`)** — Creator-signed text pinning
  app-id → publisher pubkey → caps/priority ceilings. Loaded once at
  boot as a snapshot.
- **Userspace** — code running in Ring 3 (apps/guests), as opposed to
  the kernel (Ring 0). Syscalls are the boundary.
- **W^X** — write-xor-execute memory protection: no page is both
  writable and executable. Enforced for apps and APDRV sections.
- **ZYRIX** — Purple OS's planned native package manager (kernel-side
  effort). Not implemented in this SDK; helpers here only validate
  manifests/catalog entries.
