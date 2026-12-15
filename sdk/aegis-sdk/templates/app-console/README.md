# Console application template

A console-capability application that queries the GUI ABI version and
the startup record, then reports resource/metadata section sizes over
the serial console before exiting.

## Build

```sh
bash build.sh        # or: aegis build --app .
```

## Validate & package

```sh
aegis check .
aegis inspect <your-bundle>.apapplication
```

## Expected output

On-target: lines such as `GUI ABI version: 1` and
`startup resources=<n> metadata=<n>`, then exit 0. Section sizes are 0
unless the bundle was packed with `--resources`/`--metadata` payloads.

## Known limitations

- Output goes to the serial console only; there is no stdin/argv channel
  in GUI ABI v1 for apps.
- The startup record's window fields are meaningful for GUI tasks; this
  template deliberately requests no GUI capability.
- Reading arbitrary PurpleFS files is not available through the GUI ABI
  (see `SDK/docs/PURPLE_OS_AND_ABI.md`); bundle resources/metadata are
  the supported way to ship read-only data with an app.
