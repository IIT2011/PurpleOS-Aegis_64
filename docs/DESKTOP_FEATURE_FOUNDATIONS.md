# Desktop feature foundations

> **2026-12-16:** design record; the implemented surface is the GUI ABI
> (`docs/PURPLE_GUI_ABI.md`, calls `0x1100–0x111F` incl. spawn/DNS/roots/
> ZYRIX dispatch) and compositor in `src/compositor/`. Where this design
> and the ABI doc disagree, the ABI doc + code win.

Purple OS already has a native compositor, isolated application ABI, searchable
application launcher, dynamic dock, settings app, VFS, display controls, task
telemetry, and signed application catalog. This work adds shared primitives
before expanding the individual product surfaces:

- Four named workspaces with window ownership and `Ctrl+Alt+1..4` switching.
- A shared, bounded preference store and GUI ABI calls for reading preferences
  and saving global settings. Purple Settings is the only GUI writer.
- Bounded notification history with levels, read state, dismissal, and IDs.
- Bounded clipboard history that rejects private data and coalesces duplicates.
- Persistent optional dock pins for installed applications.
- Three selectable desktop backgrounds rendered by the compositor.
- Focus Mode toggle (`Ctrl+Alt+F`) with an active state shown in the top bar.
- Purple Settings controls the launcher shortcut (Alt+Space, Alt+L, or Alt+P).
- Saved appearance accents and glass theme colors affect the desktop top bar.
- Purple Settings can assign VLC and Terminal to a default workspace.
- Purple Settings provides persistent Reduce Motion and High Contrast options.
- Existing window events, keyboard modifiers, VFS operations, task inventory,
  application trust policy, and display/audio/power controls remain the service
  layer for the corresponding native apps.

Preference data is versioned and stored in `/Users/<local-user>/desktop.prefs`,
outside the signed system component manifest. Settings work during a read-only
boot and remain session-only; a writable volume makes them persistent.

Workspace switching is available in the native desktop now: `Ctrl+Alt+1` through
`Ctrl+Alt+4` select Main, Work, Media, and Tools. `Alt+Tab` and `Alt+Shift+Tab`
share a centralized action binding table with the launcher and workspace keys.
`Ctrl+Alt+O` opens the window overview, `Ctrl+Alt+N` opens notifications,
`Ctrl+Alt+V` opens clipboard history, and `Ctrl+Alt+F` toggles Focus Mode.
`Ctrl+Alt+S` saves a compact BMP screenshot to the active user's Desktop and
posts its path in Notifications.
Purple Settings can pin VLC and select Nebula, Aurora, or Rose Dusk wallpaper;
these settings are stored in the per-user preference file.
The same wallpaper choices select the Purple, Ocean, or Rose boot splash
palette, which is applied on the next boot without changing the logo asset.

On a profile's first boot, the desktop installs a temporary 4-digit PIN (`1234`)
and requests it at login. Users can replace it in Account & Trust. `Ctrl+Alt+L`
locks the active desktop, where the saved PIN and Enter restore access. The salted
PBKDF2-HMAC-SHA256 verifier is stored in protected system configuration; the PIN
itself is never stored. This is not disk encryption.

## Feature map

| # | Feature | Foundation available |
|---:|---|---|
| 1 | Workspace switcher | Four named workspaces, window assignment, keyboard switching |
| 2 | Window snapping | Window geometry, work-area bounds, and resize events |
| 3 | Overview mode | Visible-window enumeration and focus/raise operations |
| 4 | Shortcut editor | Settings can rebind each built-in action's key; default modifier combinations are preserved |
| 5 | Focus mode | Workspace state, notification read/dismiss API, preference storage |
| 6 | Clipboard history | Bounded history API with private-content exclusion |
| 7 | Quick launcher | Authenticated app catalog and searchable launcher panel |
| 8 | Custom dock | Dynamic dock plus persistent installed-app pins in Settings |
| 9 | Per-app window rules | Settings assigns VLC, Terminal, Purple Files, and Purple Settings to a workspace |
| 10 | Drag-and-drop files | Purple Files moves a dragged item onto a destination folder |
| 11 | Theme editor | Saved accent and glass theme colors affect desktop shell |
| 12 | Wallpaper picker | Three compositor-rendered backgrounds with saved selection |
| 13 | Icon theme selector | Tabler is the built-in shell and app icon style |
| 14 | Display settings | Existing resolution controls and preference storage |
| 15 | Sound settings | Quick Settings exposes the HDA master output volume slider |
| 16 | Power profiles | Quick Settings applies Intel HWP energy/performance hints when advertised by the CPU |
| 17 | Accessibility options | Persistent Reduce Motion and High Contrast desktop behavior |
| 18 | Lock screen | Optional kernel-checked persistent per-profile PIN verifier, input blocking, retry delay, and lock-screen surface |
| 19 | Boot splash selector | Three persisted palettes used by the boot splash renderer |
| 20 | User profiles | Creator-signed profiles use private home modes and VFS identity checks; apps and preferences reload on switch |
| 21 | File manager | Existing VFS, directory listing, and Purple Files app |
| 22 | System monitor | Dock panel shows memory use and running GUI task state |
| 23 | Storage analyzer | Purple Settings parses df totals and renders used/free capacity |
| 24 | Task manager | Dock panel focuses or stops native apps with protected task APIs |
| 25 | Settings search | Existing category search and shared setting keys |
| 26 | Notification center | Bounded notification queue with levels and unread state |
| 27 | Screenshot tool | `Ctrl+Alt+S` saves a bounded, scaled BMP screenshot |
| 28 | Archive manager | Purple Files extracts bounded uncompressed TAR files safely |
| 29 | Text editor | Existing VFS write path and native window/event ABI |
| 30 | Software center | Purple Files installs, updates, and removes user bundles already authorized by APTRUST1 |

Purple Files exposes installation from the selected `.apapplication` file's
context menu and removal from the per-user app folder. Install/update verifies
the signed bundle against the system's approved app ID and publisher key,
writes into the active profile, then updates the launcher catalog. Removal
refuses running apps and restores a system version when present. The kernel
caps signed bundles at 128 MiB (`apapplication::MAX_BUNDLE_BYTES`), independent
of the mounted AegisFS format; the packer caps them at 32 MiB (see
`docs/PURPLE_GUI_ABI.md`).

Notifications and clipboard history are visible from desktop panels. Apps can
submit bounded notifications and clipboard text through the GUI ABI; private
clipboard entries are ignored. These features are integrated into the
compositor and existing apps rather than shipped as 30 separate applications.

## Current visual implementation

The following desktop styling and interaction layer is implemented on top of
the foundations above:

- **Obsidian Minimal and Aurora Amethyst:** Purple Settings selects a near-black
  minimal surface treatment or a violet glass treatment with restrained teal
  and pink highlights. Lavender Light and Amethyst Dark palette choices are
  available under Desktop Visual Options.
- **Workspace visuals:** Main, Work, Media, and Tools appear as clickable
  colored chips in the top bar. Work, Media, and Tools receive subtle tint and
  star accents rendered over the currently selected wallpaper; Main has no
  accent. The selected wallpaper asset is preserved by workspace switching.
- **Dock and app menu:** The dock shows running indicators and hover highlights
  with a restrained lift/reflection effect. Reduce Motion suppresses those
  animations. The app menu uses larger icons, System & productivity and Media
  headings, and a recent-running-app row based on current window focus order.
- **Clock and windows:** The top bar clock uses a softly accented glass pill.
  Focused windows receive the selected accent edge and inactive windows a
  quieter edge.
- **Accessibility and desktop widget:** Settings offers white, lavender,
  high-contrast, and large cursors, plus Reduce Motion and an optional compact
  widget showing workspace, time, and memory use.

Visual preferences use the shared bounded `PURPLEPREFS1` profile file described
above. Writable storage persists the settings; read-only images apply them for
the current session and report that they were not saved. For the component
boundaries, preference keys, render order, and visual validation gaps, see
[Desktop visual architecture](DESKTOP_VISUAL_ARCHITECTURE.md).

## Remaining work and limits

- Validate persistence across reboot with a writable AegisFS image. The latest
  visual QEMU review used a read-only disk, so that run verified the session
  behavior but not disk persistence.
- Extend automated guest coverage for theme controls, cursor choices,
  reduced-motion behavior, workspace wallpaper accents, and multiple display
  sizes. Current evidence is visual QEMU inspection at 1280x800 plus successful
  kernel and Settings builds.
- The app-menu recent row tracks running windows, not a persistent list of
  recently closed apps.
- Desktop widgets currently provide clock/workspace and physical-memory
  information; separate CPU-load and audio widgets are not implemented.
- Workspace wallpaper accents tint the selected wallpaper. There are not
  separate saved galaxy image files per workspace.
- Per-profile preference paths do not provide ACL-based filesystem isolation.
- Hardware 3D rendering remains independent and is not required by this
  software-composited desktop.
