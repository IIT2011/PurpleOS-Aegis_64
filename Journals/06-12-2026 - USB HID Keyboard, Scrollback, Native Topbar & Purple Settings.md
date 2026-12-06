# 06-12-2026 — USB HID Keyboard, Scrollback, Native Topbar, Purple Files Overhaul & Purple Settings

## Summary

Completed desktop usability, input hardware, file-manager safety, and app integration upgrades across the Aegis64 kernel and Ring 3 GUI suite:

1. **xHCI USB HID Boot Keyboard (`src/drivers/usb.rs`, `src/drivers/keyboard.rs`, `src/kernel/shell.rs`)**:
   - Upgraded xHCI initialization with PCI bus mastering, 64-bit BAR0 handling, Event Ring + ERST setup, port reset, slot/address configuration, Device & Config descriptor parsing, and Boot Protocol (`usb-kbd`) interrupt IN polling.
   - Wired decoded HID keystrokes and modifier/CapsLock state into `keyboard::inject_usb_input` so QEMU `-device qemu-xhci -device usb-kbd` delivers full keyboard input to AegisShell and focused Ring 3 GUI apps (`Purple Terminal`, `Purple Files`, `Purple Settings`).
   - Updated `Shell::step()` to drain up to 16 buffered compositor keyboard bytes per tick.

2. **PS/2 Scroll Wheel & Terminal Scrollback (`src/drivers/mouse.rs`, `src/compositor/`, `Apps Sources/Terminal/src/purple.rs`)**:
   - Enabled IntelliMouse 4-byte wheel detection in `mouse.rs` and packed signed scroll delta into `EVENT_POINTER` `detail >> 8` without coalescing away scroll events.
   - Added mouse wheel scrolling and an interactive right-edge scrollbar (click & drag) alongside `PageUp`/`PageDown` in `Purple Terminal`.

3. **Native Topbar Cleanup & Dock Integration (`src/compositor/desktop.rs`, `src/kernel/app_runtime.rs`)**:
   - Removed the `"Finder"` fallback label (replaced with `"Purple OS"`) and removed the fake global menu bar (`File Edit View Go Window Help`, etc.).
   - Enabled CSD (`is_csd`) for `purple.settings` and connected Dock Settings icon (`index 4`) to `purple.settings`.

4. **Purple Files Redesign & System Protection (`Apps Sources/Purple Files/`, `src/kernel/shell.rs`)**:
   - Added bounded GUI fileops (`touch`, `write`, `cp`, `mv`, `rm`, `rmdir`) and `trust.policy`-checked `launch` in `gui_pipeline`, strictly denying mutations under `/System`, `/Boot`, `/Recovery`, `/proc`, `/dev`, `/`, and `/Users`.
   - Fixed `list_dir` in `Purple Files` so empty `ls -la` directories no longer fall back to plain `ls` and parse header text as fake files, removed the `SYSTEM (PROTECTED)` sidebar category and Home read-only warning banner, added `Edit` text note support, wheel scrolling, and kernel-error feedback.

5. **Purple Settings Port (`Apps Sources/purple-settings/`, `scripts/sign_and_stage_apps.sh`)**:
   - Updated `.cargo/config.toml`, `Cargo.toml`, `build.sh`, `src/main.rs`, `src/sys.rs`, and `src/ui.rs` to target `sdk/gui/purple_gui.ld` (`code-model=large`, `--stack 262144`), render using bundled `Inter-Regular.ttf`, default to `/Users/aegis`, remove idle full-screen blur churn, and query live `cpuinfo`, `mem`, `df`, `mount`, `devices`, `ifconfig`, and scroll wheel events.
   - Added `scripts/sign_and_stage_apps.sh` to sign `build/applications/trust.policy` with the offline Creator RSA-2048 key and rebuild `disk.img` / `aegis64-uefi.img`.

## Verification

- `make build`: passed cleanly (`target/kernel.elf`).
- `Apps Sources/Purple Files`, `Apps Sources/Terminal/native`, and `Apps Sources/purple-settings`: built cleanly for `x86_64-unknown-none`.
- Headless QEMU + QMP verification:
  - `USB: xHCI USB 3.0 Host Controller online` + `USB: HID Boot Keyboard ready on xHCI Slot` verified with `-device qemu-xhci -device usb-kbd` + QMP `send-key`.
  - `scripts/test_gui_keyboard.py`: passed (3/3).
  - `scripts/test_ring3_isolation.py`: passed (17/17).
  - QMP screendump verified clean native topbar (no Finder/global menus) and `Purple Files` Home/sidebar layout.
