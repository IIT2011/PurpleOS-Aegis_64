# Minimal application template

The smallest useful Purple OS program: one serial-console write and a
clean exit. Use it to verify your toolchain end to end before adding
features (each capability you add must be requested in `app.toml` and
granted by kernel policy at install/launch).

## Build

```sh
bash build.sh
# or, from an SDK checkout: aegis build --app .
```

Produces a freestanding ELF under `target/x86_64-unknown-none/release/`.

## Validate & package

```sh
aegis check .                                   # manifest/layout rules
aegis package --app . --apexec <APEXEC> --dev-key --out {{APP_ID}}.apapplication
aegis inspect {{APP_ID}}.apapplication          # offline structure/signature check
```

ELF→APEXEC conversion uses the canonical kernel packer
(`$PURPLE_OS_ROOT/scripts/package_gui_app.py`); `aegis package` also
accepts an APEXEC directly. `--dev-key` bundles are development-only and
will not load under the production trust policy.

## Expected output

On-target (signed test image): the line `hello from a minimal Purple OS
app` on the serial console, process exits 0. On a development host the
app cannot run (freestanding bare-metal ELF) — build/format validation
is the host-side check.

## Known limitations

- No arguments, environment, or stdin handling: GUI ABI v1 defines none
  for this class. Console *output* (serial log) is the only console API.
- General filesystem access is not available to GUI-ABI apps; see the
  filesystem note in `SDK/docs/PURPLE_OS_AND_ABI.md`.
