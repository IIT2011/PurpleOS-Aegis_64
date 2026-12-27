# Purple Desktop visual architecture

> **2026-12-16:** design record for the software compositor. Updated 2026-12-27 (adds Glassy fluid subengines `action_fluid`, `snap_fluid`, `surface_glass`, `tray_fluid` and AegisDRM `src/kernel/drm_ipc.rs`).
> Current implemented behavior: `docs/PURPLE_GUI_ABI.md` + `src/compositor/`
> (glass `0x110C`, preferences `0x110E/0x110F`, notifications/clipboard).
> Hardware 3D remains experimental (`docs/EXPERIMENTAL_SUBSYSTEMS.md`).

This document describes the compositor and appearance work present in the
current tree. The desktop is a native framebuffer application environment: it
uses the CPU software compositor and remains usable without a working 3D GPU
driver. The visual layer does not modify the user's selected wallpaper asset.

## Component ownership

| Component | Responsibility |
| --- | --- |
| `src/compositor/mod.rs` | Owns desktop state, active workspace, events, scene invalidation, and presentation. |
| `src/compositor/pipeline.rs` | Orders wallpaper, widget, window, shell-panel, and cursor rendering. |
| `src/compositor/desktop.rs` | Draws top bar, workspace chips, clock, dock, app menu, panels, and optional widget. |
| `src/compositor/wallpaper.rs` | Loads/scales the selected wallpaper and caches it by size, wallpaper choice, and workspace. |
| `src/compositor/window.rs` | Draws title bar and focus-dependent window frame. |
| `src/compositor/cursor.rs` | Draws the selected software cursor preset. |
| `src/compositor/workspaces.rs` | Defines bounded workspace IDs and the Main, Work, Media, and Tools names. |
| `src/kernel/preferences.rs` | Loads, validates, reads, updates, and persists bounded desktop preferences. |
| `applications/purple-settings/src/ui.rs` (applications repo) | Exposes appearance, accessibility, wallpaper, and workspace controls. |

## Render and interaction flow

The pipeline restores damaged wallpaper regions from a scaled cache, draws the
optional widget card beneath app windows, composites windows on the active
workspace, draws the shell bar and dock, draws the active panel, then draws the
cursor. This ordering keeps the widget behind app windows and keeps cursor
updates separate from full-scene redraws. A workspace or visual preference
change invalidates the relevant scene and wallpaper cache.

The top bar renders clickable workspace chips. Workspace selection changes
window visibility and the cached wallpaper accent together. `Ctrl+Alt+1` to
`Ctrl+Alt+4` select Main, Work, Media, and Tools. Settings can also associate
supported app IDs with a workspace; an app launch applies that rule.

The dock represents running and pinned apps, shows running indicators, and
animates a small icon lift on hover. Reduce Motion disables that lift and the
reflection effect. The app menu is grouped into System & productivity and
Media, with larger app icons and a recent-running-app row. The recent row is
derived from currently running windows ordered by focus/raise history; it is
not a durable history of closed applications.

## Visual behavior

- **Obsidian Minimal:** near-black glass surfaces, one selected purple accent,
  reduced reflections, and a flatter bar/title treatment.
- **Aurora Amethyst:** violet glass with restrained secondary teal and pink
  accents. Other existing appearance presets remain available.
- **Workspace backdrop accents:** Work, Media, and Tools receive faint color
  tints and small workspace-specific star clusters. Main receives no overlay.
  These effects are rendered over whichever wallpaper is selected; they do
  not replace or rewrite the wallpaper file.
- **Workspace chips, ambient clock & live indicators:** compact colored chips identify the
  active desktop; the top-bar clock renders a solid `HH:MM` colon in a softly emphasized glass pill alongside dynamic battery/AC and audio volume indicators, and shutdown/restart actions render a 16-frame animated transition.
- **Window focus:** the focused window gets a thin accent outline; inactive
  windows use quieter borders.
- **Light and dark palettes:** Lavender Light and Amethyst Dark change shell
  and settings surfaces while preserving the wallpaper choice.
- **Cursors:** Settings offers white, lavender, high-contrast, and large
  presets. High contrast outlines the cursor in the software renderer.
- **Widget:** an optional compact card displays current workspace, RTC time,
  and approximate physical-memory use. It is informational and noninteractive.
- **Reduced motion:** disables dock lift and reflection animation. The Settings
  app also suppresses its animated blur when Reduce Motion is enabled. Saver
  power profile currently implies reduced motion as well.
- **Software display fallback:** when no hardware 3D queue is ready, backdrop
  blur, window shadows, translucent shell fills, native glass windows, and
  Settings' own blur continue through CPU software composition. This display
  path remains independent of hardware 3D readiness.

## Preferences and persistence

`src/kernel/preferences.rs` implements the `PURPLEPREFS1` key/value format.
The store is bounded to 40 entries, 32-byte keys, 64-byte printable values,
and a 4096-byte file. It reads from the active profile's
`/Users/<user>/desktop.prefs`. Settings updates the in-memory store first and
then attempts a VFS write and storage sync. Readers are not held behind that
filesystem I/O. Persistence uses a nonblocking writer gate, so a concurrent
update remains in memory and reports session-only instead of waiting behind a
disk write. The ABI reports whether its update reached disk. Invalid or
malformed files are ignored and defaults are used.

The principal keys include:

| Key | Meaning |
| --- | --- |
| `desktop.appearance` | Comma-separated theme, accent, and glass selection. |
| `desktop.visual` | `0` dark, `1` light. |
| `desktop.cursor` | Cursor preset index. |
| `desktop.widgets` | `0` disabled, `1` enabled. |
| `desktop.accessibility` | Reduce Motion and High Contrast flags. |
| `desktop.wallpaper` | Selected wallpaper index. |
| `desktop.splash` | Boot-splash palette selection. |
| `desktop.dock` | Saved dock pin state. |
| `desktop.hk.*` | Desktop action shortcut bindings. |

Preference data is ordinary user configuration. It is not encrypted and does
not provide filesystem isolation or an authorization boundary. Do not store
PINs, signing credentials, or other secrets in this file.

## Related desktop services

The same desktop foundations include bounded notifications and clipboard
history, dock pinning, Focus Mode, shortcut preferences,
display/audio controls, task and memory telemetry, screenshot capture, and
profile-aware preference loading. The app catalog continues to enforce the
existing signed-bundle trust policy. See
[Desktop feature foundations](DESKTOP_FEATURE_FOUNDATIONS.md) and the
[Purple GUI ABI](PURPLE_GUI_ABI.md) for service and application boundaries.
The icon and font sources used by the shell are listed in
[Third-party notices](../THIRD_PARTY_NOTICES.md).

## Work remaining

- Verify preference write/read persistence across reboot on a writable AegisFS
  disk; the last visual QEMU inspection used a read-only image and confirmed
  session-only status.
- Expand QEMU interaction coverage for all appearance and accessibility
  controls, dock/app-menu navigation, Global Application Bar dropdowns, and
  window focus/animation styling at multiple framebuffer sizes.
- Validate contrast and cursor sizing on physical displays and additional
  resolutions. Current visual inspection was on a 1280x800 QEMU framebuffer.
- Hardware 3D acceleration is separate work; the current desktop renderer is
  software-based.
- Profile home filesystem ACL isolation is not implemented. Preference paths
  follow the selected profile, but that alone is not filesystem isolation.
