# Troubleshooting and common mistakes

Start with `aegis doctor` — most failures are environment, not code.

| Symptom | Likely cause | Fix |
|---|---|---|
| `aegis: SDK root not found` | CLI run outside a checkout | `cd` into the repo or set `AEGIS_SDK_ROOT` |
| `target x86_64-unknown-none [miss]` | rustup target absent | `rustup target add x86_64-unknown-none` |
| Build fails: linker script not found | No project/SDK/kernel linker script | `aegis doctor` shows which locations were checked; set `AEGIS_SDK_ROOT`/`PURPLE_OS_ROOT` or copy `purple_gui.ld` into the project |
| Build succeeds, app "does nothing" on host | Freestanding ELF cannot run on host OS | Expected. Validate offline (`aegis inspect`); on-target needs the signed-image flow (`aegis run` prints the plan) |
| `check` errors on id | Uppercase/underscore/>21-byte id | Use lowercase dotted segments, ≤21 bytes (`aegis new` derives this from the name) |
| `check` warns caps exceed 0x07 | Requesting NETWORK/SYSADMIN bits | Today's envelope is caps ⊆ 0x07; see `PURPLE_OS_AND_ABI.md` |
| Packaged bundle rejected on-target | Publisher not in signed trust policy, or dev key used | Enroll the publisher pubkey via Creator-signed policy + rebuild image (owner step). Dev-key bundles never load in production |
| `package`: "--out filename must be <id>.apapplication" | Output name ≠ app.toml id | Rename output to `<id>.apapplication` |
| `package --elf` says packer unavailable | `PURPLE_OS_ROOT` unset/invalid | Point it at a PurpleOS-Aegis_64 checkout, or pack from `--apexec` |
| DNS template logs kernel error for real hosts | No network/resolver in test environment | `localhost` always works in-kernel; other names depend on kernel net state. Errors are logged as negative errno — that is the honest result |
| `inspect` a `.apdrv`: signature trailer malformed | Unsigned builder fixture (no trailer) | Expected for fixture mode; kernel rejects unsigned modules. Signed modules need the owner Creator key |
| `inspect` a `.apdrv`: CRC mismatch | Corrupted/tampered file (or wrong file type) | Rebuild; never bypass CRC |
| `aegis run` exits 3 | By design on host | Follow the printed signed-image plan, or use `--dry-run` to preview it |
| `aegis sdk update` exits 3 | By design | Update the checkout manually with git; the SDK never modifies itself |
| Generated project fails to build inside the SDK repo | Parent workspace interference | Templates carry their own `[workspace]`; if you removed it, restore it |

## Common design mistakes

- **Requesting capabilities you don't use** — least privilege is
  policy-enforced; unused bits can get a bundle rejected.
- **Treating manifest text as identity** — author labels and catalog
  entries prove nothing; keys + policy do.
- **Assuming host execution** — compile/validate offline, run on-target.
- **Assuming FS/network APIs exist for GUI apps** — they don't (ABI v1);
  use bundle resources for data and DNS-only networking today.
- **Treating fixture drivers as hardware drivers** — builder fixtures
  are structural demos with stub entrypoints (see `DRIVER_DEVELOPMENT.md`).
- **Committing keys** — seeds/PEMs passphrases never enter the repo;
  `dev-keys/` and `*.pem`/`*.key` are gitignored, keep it that way.
- **Wrapping raw syscall numbers in app code** — use
  `purple-application-api`; literals belong in that one library.
