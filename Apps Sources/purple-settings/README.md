# Purple Settings

Purple Settings exposes runtime telemetry and Bochs VBE resolution controls. The app checks the mode command result before reporting success. Hardware 3D can remain unavailable while Settings runs.

Heavyweight native freestanding Rust (`x86_64-unknown-none`) Settings application for **Purple OS** (`.apapplication` v2 / GUI ABI v1).

## Features

- **Dual-Layer Live Blur Engine**:
  - Compositor **Live Aero Glass (`0x110C`)** with translucent `ARGB8888` surfaces.
  - Real-time **3-pass separable box/Gaussian blur** (`0..24px` radius) + frosted noise grain + animated aurora backdrop + Night Light color temperature tinting, all rendered in pure integer `no_std` Rust into `0x1108` offscreen buffers.
- **9 Full Settings Categories**:
  1. **System & About**: Kernel/ABI metadata, PID (`39`), live `tasks` / `devices` / `native` telemetry.
  2. **Appearance & Blur**: Theme presets, Live Aero toggle (`0x110C`), Blur Radius slider, Glass Opacity slider, Accent color swatches, Reduced Motion toggle.
  3. **Display & Compositor**: Resolution & UI scale presets, Frame pacing, Night Light warmth slider, live `compositor` / `video` telemetry.
  4. **Account & Security**: Local account home (`/Users/<username>` via `0x110B`), `trust.policy` & Creator signature status, capability matrix, lock timeout.
  5. **Network**: Live `ifconfig` viewer, Wi-Fi / Ethernet / USB Tethering toggles, DNS & Proxy settings.
  6. **Storage**: PurpleFS breakdown chart & `/System/Applications` + home directory inspection.
  7. **Apps & Permissions**: Installed `.apapplication` viewer with capability & priority badges.
  8. **Input & Keyboard**: Repeat rate, pointer speed, natural scroll, and an interactive **Live Key & Pointer Tester**.
  9. **Developer & ABI**: 256 MiB / 512-mapping arena monitor, `0x110A` command tester, and **Heavy Blur Stress Benchmark**.
- **Global Settings Search** & **Right-Side macOS-Style Circular Window Controls**.

## Building & Packaging

```sh
./build.sh
```

Or manually:

```sh
RUSTFLAGS="-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 -C link-arg=-T../../sdk/gui/purple_gui.ld -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096" \
  cargo build --release --target x86_64-unknown-none

python3 ../../scripts/package_gui_app.py pack \
  target/x86_64-unknown-none/release/purple-settings \
  build/purple.settings.apapplication \
  --id purple.settings \
  --name "Purple Settings" \
  --version 1.0.0 \
  --author "Purple OS" \
  --description "System settings with Live Aero blur and real-time telemetry" \
  --priority 2 \
  --shell \
  --width 800 \
  --height 500 \
  --stack 262144 \
  --resources ../../assets/fonts/Inter/Inter-Regular.ttf \
  --key publisher.pem
```

Run `./scripts/sign_and_stage_apps.sh` from the repository root (with your Creator key passphrase) to register `purple.settings` in `build/applications/trust.policy`, sign `trust.policy.sig`, and rebuild disk images.
