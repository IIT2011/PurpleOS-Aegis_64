# Purple Files

Purple Files uses the native software compositor. Recent source changes update its Inter text rendering, controls, and client-side window decoration.

Native freestanding Rust (`x86_64-unknown-none`) file explorer for **Purple OS** (`.apapplication` v2 / GUI ABI v1).

## Features

- **Live Aero Glass UI & Inter Typography**: Uses `0x110C` backdrop glass with `ARGB8888` translucent obsidian-plum surfaces, anti-aliased rounded geometry, and bundled `Inter-Regular.ttf` outline rasterization via `sdk/gui/inter.rs`.
- **Right-Side macOS-Style Window Controls**: Circular Minimize (`#FEBC2E`), Maximize/Restore (`#28C840`), and Close (`#FF5F57`) buttons aligned on the right side of the headerbar with hover glyphs.
- **Navigation & Views**:
  - Sidebar quick access (`Home`, `Desktop`, `Documents`, `Apps`, `Temp (/tmp)`) plus live `PurpleFS: RO/RW` & `AegisDetect Active` indicator
  - Back / Forward history, Up to parent, vector Refresh, editable path bar (`Ctrl+L`)
  - **Grid View** and **List View** with sorting (Name, Size, Type + ascending/descending toggle), scrollbar + wheel scrolling, and live search filtering (`Ctrl+F` or `/`)
  - Collapsible **Inspector & Text Preview** pane with protection badges
- **Standard File Operations & System Restrictions** (via GUI ABI v1 Shell capability `0x04` / `0x110A`):
  - Open folder / Launch `.apapplication` / Edit text note (`Edit`)
  - New Folder, New File, Rename, Copy, Cut, Paste, Delete (with confirmation & exact kernel feedback)
  - Strict system-path protection blocking edits/deletions/renames under `/System`, `/Boot`, `/Recovery`, `/proc`, `/dev`, `/`, and `/Users`
  - Right-click context menu & keyboard shortcuts

## Building & Packaging

1. Ensure the `x86_64-unknown-none` target is installed:
   ```sh
   rustup target add x86_64-unknown-none
   ```
2. Build the static ELF using your repository's `sdk/gui/purple_gui.ld` (or run `./build.sh`):
   ```sh
   RUSTFLAGS="-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 -C link-arg=-T../../sdk/gui/purple_gui.ld -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096" \
     cargo build --release --target x86_64-unknown-none
   ```
3. Package into `purple.files.apapplication` (requests GUI `0x02` + Shell `0x04` = `0x06`, 256 KiB stack for the Inter rasterizer, and `Inter-Regular.ttf` resource):
   ```sh
   python3 ../../scripts/package_gui_app.py pack \
     target/x86_64-unknown-none/release/purple-files \
     ../../build/applications/purple.files.apapplication \
     --id purple.files \
     --name "Purple Files" \
     --version 1.0.0 \
     --author "Purple OS" \
     --description "Native file explorer with Live Aero glass" \
     --priority 2 \
     --shell \
     --width 800 \
     --height 520 \
     --stack 262144 \
     --resources ../../assets/fonts/Inter/Inter-Regular.ttf \
     --key publisher.pem
   ```
4. Add the printed `trust.policy` line (`purple.files <pubkey_hex> 6 2`) to `stage/trust.policy`, sign with `creator.pem`, and build the disk image.
