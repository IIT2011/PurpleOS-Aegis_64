# Capability matrix

Status meanings: **Complete** = implemented and tested in this repo;
**Partial** = works within stated limits; **Experimental** =
fixture/simulation-grade; **Blocked** = needs kernel-side work (exact
blocker named); **Planned** = designed, not built. Nothing here claims
on-target execution unless it says so — most validation is offline
(build + format + signature), because on-target runs need a
Creator-signed image.

| Capability | Status | Evidence / blocker |
|---|---|---|
| `aegis doctor` / `info` | Complete | Live probes, JSON output, exit codes; tested locally |
| `aegis new app` (5 templates) | Complete | Generated + built + `aegis check` for minimal/console/ui/network/zyrix |
| `aegis new driver` | Partial | Generates source + fixture flow; see driver row below |
| `aegis build` (freestanding) | Complete | Builds all templates + integrated apps for `x86_64-unknown-none` |
| `aegis check` (manifest/layout) | Complete | Mirrors kernel id/caps/geometry rules; warns beyond today's envelope |
| `aegis inspect` `.apapplication` | Complete | Parses real shipped bundles; `--pubkey` Ed25519 verification exercised both signing paths |
| `aegis inspect` `.apdrv` (+GPU) | Complete (structural) | Parses real kernel-built modules (e.g. e1000); signature authenticity kernel-only by design |
| `aegis package` (APEXEC+seed/dev-key) | Complete | Sign → re-parse → self-verify; tamper rejection tested |
| `aegis package` (ELF via kernel packer) | Partial | Delegates to canonical `package_gui_app.py`; needs `$PURPLE_OS_ROOT` + owner PEM |
| `aegis test` | Partial | Host tests + freestanding build check, reported distinctly; no host execution faked |
| `aegis run` (host) | Blocked (by design) | Direct host execution impossible for freestanding bundles; exit 3 with plan |
| `aegis compile` + dev OS (SDK/devos) | Complete (dev-only) | QEMU-proven: embed unsigned app -> prompt -> launch; offline zyrix, install lockdown. Dev-only feature gate; production kernel untouched |
| Dev-os direct `-kernel` boot | Experimental | Synthetic MultibootInfo fallback exists; supported path is UEFI dev image (QEMU rejects ELF64 multiboot1) |
| `aegis clean` / `docs` | Complete | cargo clean + out/; doc index with `--open` |
| `aegis zyrix validate/catalog/check-manifest` | Partial | Validation + catalog emission only; refuses fabricated `stable` entries |
| ZYRIX resolution/install/transactions | Planned (kernel-side) | Separate agent's effort; SDK intentionally implements none of it |
| Rust → APDRV relocatable packaging | Blocked | No upstream pipeline; builder emits hand-assembled fixtures only |
| Driver template | Experimental | Rust entrypoints compile; packaged `.apdrv` is the kernel builder fixture, unsigned = inspection-only |
| App FS/network APIs in templates | Partial/Blocked | GUI ABI v1: no general FS, no sockets. DNS template works within kernel resolver limits |
| UI template | Complete (build/validate) | GUI ABI v1 window/present/poll; on-target visual check not run here |
| `aegis sdk install` | Partial | Layout verification + guided steps; no binary installer exists yet |
| Command registry (`sdkcmds.dtbase`) + `list/search/which/completions/cmd` | Complete | Mirrors kernel `cmd.dtbase` record format (SHA-256 checksum, not Creator RSA); generate/verify/info tested, parity enforced by test |
| `aegis sdk update` | Blocked (by design) | Guidance only; SDK never self-modifies |
| CI (GitHub-hosted) | Planned/pending | Workflows prepared locally; first remote run pending workflow-scope push |
| aarch64 SDK support | Blocked | Kernel aarch64 is a stub; target is x86_64 only |

## Templates verified

Generated with `aegis new`, then built (`x86_64-unknown-none`) and
`aegis check`-validated: `app-minimal`, `app-console`, `app-ui`,
`app-network`, `app-zyrix` (all Complete above). `driver-minimal`:
stage-1 Rust compile + stage-2 fixture build + `aegis inspect` on
builder output (Experimental above — read its README limits).

## Security posture

No verification is weakened anywhere in the SDK: signature/CRC/policy
failures are hard errors, dev keys are labelled and refused for
`stable`, and kernel AegisDetect remains the only trust authority.
See `SECURITY_AND_TRUST.md`.
