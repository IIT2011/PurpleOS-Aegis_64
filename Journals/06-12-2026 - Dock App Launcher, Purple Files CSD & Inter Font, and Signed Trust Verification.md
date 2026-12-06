# 06-12-2026 — Dock App Launcher, Purple Files CSD & Inter Font, and Signed Trust Verification

**Components:** Native Compositor (`src/compositor/desktop.rs`, `window.rs`, `client.rs`, `mod.rs`), Application Runtime (`src/kernel/app_runtime.rs`), Shell (`src/kernel/shell.rs`), Purple Files (`Apps Sources/Purple Files/`), Purple Terminal Config (`Apps Sources/Terminal/native/.cargo/config.toml`), Trust Root (`src/crypto/creator.rs`, `build/`)

---

## 1. Issues Resolved

1. **Dock App Launching ("Not installed"):**
   - `desktop::app_panel()` previously mapped dock icons `0` (Terminal), `1` (Files), and `3` (Code Studio) unconditionally to `Panel::DockInfo(index)` showing `"Not installed"`.
   - Added `app_runtime::launcher_for_id()`, `desktop::dock_app_id()`, and `desktop::window_matches_dock()`.
   - Clicking `Terminal` (`0`) or `Files` (`1`) in the dock now focuses/unminimizes an existing window or launches the signed `.apapplication` bundle; unbundled dock icons (such as `Code Studio`) still fall back to `"Not installed"`.

2. **Duplicate Titlebar in Purple Files (Client-Side Decoration Support):**
   - `Purple Files` renders its own 44px macOS-style header bar with navigation buttons, path bar, and right-side traffic-light controls, while the compositor previously drew an outer 32px titlebar on top of it.
   - Added `is_csd: bool` to `Window` (`src/compositor/window.rs`), enabled for `purple.files` in `app_runtime::launch()`.
   - When `is_csd` is active, the compositor omits the outer titlebar chrome while mapping the app's right-side traffic-light buttons (`Close`, `Maximize`, `Minimize`) and left header drag zone (`x < 160, y < 44`) to compositor actions, keeping the navigation buttons and path bar clickable.

3. **Purple Files Directory Listing Parsing (`ls -la`):**
   - `Purple Files` queries directories via `ls -la <path>` (`SYS_SHELL_COMMAND`). Previously `shell.rs` emitted tabular headers/dividers (`Directory Listing of /`, `---`, `1 <DIR> ...`) for `ls -la`, which caused `Purple Files` to render separator lines and row numbers as filenames.
   - Updated `show_list()` in `src/kernel/shell.rs` so `ls -la` / `ls -al` outputs clean `drwxr-xr-x` / `-rw-r--r--` entries while preserving `ls` and `ls -l` output for interactive CLI and existing tests.

4. **Inter Typography in Purple Files:**
   - Added `ttf-parser` (`0.25.1`, `no-std-float`) and `src/inter.rs` (using `sdk/gui/inter.rs`) to `Apps Sources/Purple Files`.
   - Updated `src/font.rs`, `src/gfx.rs`, and `src/main.rs` to initialize `Inter-Regular.ttf` from `StartupInfo` resources and render subpixel anti-aliased Inter glyphs across the entire `Purple Files` UI (falling back to the 8×14 bitmap if no resource is present).
   - Updated `Apps Sources/Purple Files/build.sh` to embed `assets/fonts/Inter/Inter-Regular.ttf`, set `--width 800 --height 520`, and reserve `--stack 262144` (256 KiB) for the Inter rasterizer's stack frames.

5. **Terminal Linker Path Fix:**
   - Updated `Apps Sources/Terminal/native/.cargo/config.toml` from a hardcoded Termux path to `-Tpurple_gui.ld` (matching the local symlink).

6. **Cryptographic Trust & Signing Update:**
   - Configured local gitignored signing keys under `keys/` (`creator_private_key.pem` RSA-2048 passphrase-protected, `purple_files_publisher.pem` Ed25519).
   - Updated `CREATOR_RSA_MODULUS` in `src/crypto/creator.rs`, re-packaged and signed `build/applications/purple.files.apapplication`, updated `build/applications/trust.policy` (keeping `terminal` and `vlc` intact), and re-signed `trust.policy.sig`, `build/cmd.dtbase`, and all `.apdrv` modules in `build/drivers_apdrv/` and `build/`.

---

## 2. Verification Results

Verified on `target/kernel.elf` and signed `build/disk.img` in QEMU (`-smp 4 -m 256M`):

- **Signed System (Positive):**
  - `System/components.manifest`, `cmd.dtbase` (123 commands, `cmd verify`), and `trust.policy` authenticated at boot.
  - `8/8` matching `.apdrv` modules auto-loaded via `PurpleDetect` with W^X enforcement, plus `insmod e1000.apdrv` succeeded.
  - All 3 signed GUI apps (`purple.files`, `terminal`, `vlc`) launched and passed verification; QMP screenshots confirmed dock launch, single CSD header bar, clean folder listing, and Inter font rendering in `Purple Files`.
  - `posix test` passed `12/12` checks.
- **Unsigned / Tampered Rejection (Negative, disposable GPT images):**
  - Unsigned/zero-signature `cmd.dtbase` blocked boot (`required command database failed signature verification`).
  - Tampered/stripped `.apdrv` modules rejected by `insmod` (`APDRV signature verification failed`).
  - Tampered `purple.files.apapplication` rejected by `AegisDetect`; invalid `trust.policy.sig` rejected at boot and blocked `launch`.
  - Tampered `desktop.cfg` under a signed `components.manifest` blocked boot (`native component manifest failed verification`).
