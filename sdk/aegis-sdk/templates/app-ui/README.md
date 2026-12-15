# UI application template

A GUI ABI v1 application: uses the loader-provisioned (or creates its
own) window, presents one procedurally-filled frame, and runs an event
loop until the close request arrives.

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

On-target: a purple window titled per `app.toml` (manifest name), light
inner panel; closing the window exits 0. Pixel format is XRGB8888;
call `set_glass` before `present` for ARGB8888 acrylic (see
`purple-application-api`).

## Known limitations

- Copy-based presentation only: the compositor copies every frame; there
  is no shared-memory/GPU path for apps in ABI v1.
- No toolkit, IME, or accessibility service exists upstream yet; apps
  render pixels and decode events themselves (see integrated apps for
  full examples, e.g. `purple.settings`).
- Window count/size are kernel-limited; handle errors instead of
  assuming success (this template exits 1 on allocation/present failure).
