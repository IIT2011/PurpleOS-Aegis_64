# Purple OS / Aegis64 port

This checkout is rust-glass v0.4.0, modified to run as the **kernel desktop UI
toolkit** of Purple OS / Aegis64 (Ring 0, `no_std` + `alloc`). It is a
derivative of [rust-glass](https://github.com/MasterKPG/rust-glass) by
Mohammad (MasterKPG); the original framework and documentation are upstream
work.

The port lives here in `To be applied/rust-glass`. The PurpleOS-Aegis64
working tree already carries a copy under `third_party/rust-glass` and the
`src/ui/` integration; this document tracks the port itself, not the OS
commit.

## What changed

### 1. Feature split (`crates/rust-glass/Cargo.toml`)

- `std` (default): the original host backend - winit window, wgpu renderer,
  cosmic-text, arboard clipboard, AccessKit, the showcase.
- `kernel`: `no_std` + `alloc`, no window, no GPU, no system fonts. The
  embedding OS supplies the surface renderer and drives `Context` itself.

`lib.rs` is `#![cfg_attr(not(feature = "std"), no_std)]` with
`#[macro_use] extern crate alloc`. `app`, `headless` and the wgpu `gpu` module
are std-only.

### 2. Core made platform neutral

- `core::` / `alloc::` imports instead of `std::` throughout (`geometry`,
  `animation`, `paint`, `ui`, `input`, `material`, `theme`, `color`, widgets).
- `HashMap` -> `BTreeMap` and `std::hash::DefaultHasher` -> the deterministic
  FNV-1a `LocalHasher` (`context.rs`), so widget ids are identical on the host
  and in the kernel.
- `Quality` moved to `quality.rs` (the GPU module is std-only).
- Float math in `no_std` comes from `core_maths` (already in the graph through
  `ttf-parser`'s `no-std-float`), imported per module behind `kernel`.
- Accessibility data structures are no_std; the AccessKit tree conversion is
  std-only.

### 3. Text backend for the kernel (`text_kernel.rs`)

Same public surface as the host `text` module (`TextEngine`, `TextLayout`,
`TextStyle`, `Weight`, `TextAlign`, atlas uploads), with Inter Regular/Bold
compiled in (`crates/rust-glass/assets/`) and:

- **shaping** by `harfrust` (a pure-Rust HarfBuzz port, no_std): ligatures,
  contextual forms, Arabic joining, Indic reordering, mark positioning;
- **bidi** by `unicode-bidi`: each line is split into visual-order runs with
  the right direction per run;
- greedy word wrapping, line metrics, caret stops and hit testing, per-glyph
  font fallback, alignment that shifts glyphs and caret stops, a shelf glyph
  atlas, and a 4x4 supersampled scanline outline rasterizer.

Limitations: no vertical writing, no color emoji (no emoji font is embedded
and the outline path cannot rasterize color bitmap tables), and no monospace
face.

### 4. Icons in the kernel (`icon_kernel.rs`)

`zeno` is std-only, so kernel builds parse the same 24x24 SVG-style icon paths
(`M L C Q A Z`, absolute and relative) and rasterize them with the scanline
filler: nonzero fills, and strokes expanded into quads with round joins/caps.

### 5. Software renderer (`soft.rs`)

Consumes the framework's flattened draw list and writes 32-bit ARGB8888 -
exactly the compositor `Surface` format. It implements every shape kind
(rounded rect, glyph, sprite, image, arc, line), mask chains, clipping,
gradients, atlas sampling and an approximate glass pass (blur, tint,
brightness, rim, face, shadow). It deliberately favors correctness and
bounded memory over GPU parity: squircle corners are circular rounded corners,
and glass dispersion/refraction is approximated.

Performance work in this port:
- rounded rectangles are filled row by row with an analytic extent (no
  per-pixel square root), a 256-entry gradient LUT for large gradients and a
  direct opaque store for interior pixels;
- integer source-over blending;
- glass is processed at half resolution (downsample, three box-blur passes,
  shading) and composited at full resolution, with cached scratch buffers;
- native tile-based damage tracking (32x32 tiles): a tile is redrawn only when
  a shape/glass/mask in it changed, when it was covered last frame and is not
  now, or when the clear color changed. Clean tiles are restored from the
  previous frame; glass is reprocessed only inside the damaged bounding box
  with a read margin for correct blur. Correctness is tested by rendering the
  same multi-frame sequence with and without damage tracking and requiring
  pixel-identical output;
- overlay mode: a host can draw translucent UI on top of the live desktop
  without clearing the backdrop (used for floating panels).

Measured on the development host (`bench_desktop`, 1280x800, animated
slider, release build): a full desktop redraw costs ~62-90 ms depending on the
host's CPU allocation (the container's timing drifts by ~3x between runs, so
these are ranges from best-case runs, not guarantees). With damage tracking
the same animated desktop frame costs **~4.3 ms** (~231 fps), because only the
slider and progress bar tiles are redrawn. Glass was the largest single cost
of a full redraw (about 55% of the frame before the half-resolution change);
shape and text rasterization make up most of the rest. The UI logic itself is
~0.03 ms - everything else is pixel work.

Liquid motion: the soft renderer receives the frame time and animates glass
with it. A slow caustic travels along the rim and the lens sampling drifts, so
every glass surface moves like the GPU shader instead of being a still
overlay. The kernel bar adds a drifting specular band on top of the acrylic,
and the info card breathes its border. A unit test asserts two frames at
different times differ.

Memory: the renderer keeps the previous frame for damage restore
(`width * height * 4` bytes, 4 MiB at 1280x800) plus the atlas and scratch
buffers.

### 6. Aegis64 adapter (`crates/rust-glass-purple/`)

- `WindowEvent::from_raw([u32; 4])` decodes the compositor event records
  (`EVENT_POINTER/KEY/FOCUS/CLOSE/RESIZE/OVERFLOW`).
- `KeyDecoder` turns cooked ASCII plus ANSI escape sequences into
  `Key`/`Text` events.
- `PurpleGlass` owns a `Context` and `SoftRenderer`, keeps pointer/button
  state and the glyph atlas between frames, and runs
  `begin_frame -> draw -> end_frame -> render` into a `SoftTarget`.
- `purple_theme()` is the system theme (dark, amethyst `#A855F7` accent).
- `desktop::DesktopShell` is the reference desktop (wallpaper, top bar, dock,
  window with pages) written entirely with toolkit widgets.

## Verification

| Command | Result |
|---|---|
| `cargo test -p rust-glass --lib` | 53/53 pass (45 upstream + 8 software-renderer tests) |
| `cargo test -p purple-glass` | 11/11 pass (9 adapter + 2 desktop tests) |
| `cargo check -p showcase` | passes (std backend) |
| `cargo check -p rust-glass --no-default-features --features kernel --target x86_64-unknown-none -Z build-std=core,alloc` | passes (warnings only) |
| `cargo check -p purple-glass --target x86_64-unknown-none -Z build-std=core,alloc` | passes (warnings only) |

(`RUSTC_BOOTSTRAP=1` is needed for `-Z build-std` on the stable toolchain, as in
the kernel build.) Host tests that lay out text need interface fonts installed;
the environment used Inter from the OS asset tree. The kernel text backend
compiles Inter in, so it does not depend on system fonts.

## Wiring points

The kernel hooks are documented in `rust-glass-purple`'s `KERNEL_WIRING`:

1. `src/compositor/mod.rs`: keep a `PurpleGlass` beside `CompositorEngine` and
   pass the back buffer as a `SoftTarget`.
2. `src/compositor/client.rs`: forward the focused window's `[u32; 4]` events
   to `push_raw_event`.
3. `src/compositor/pipeline.rs`: replace the hand-drawn desktop/bar/dock with
   `DesktopShell::draw`.
4. `src/kernel/shell.rs`: call `PurpleGlass::frame` from `compositor::service()`.

The PurpleOS-Aegis64 working tree follows these points (`third_party/rust-glass`,
`src/ui/`); the OS commit is separate from this port.

## In-kernel measurements (QEMU, Dec 17)

`src/ui/metrics.rs` times the rust-glass bar and the whole desktop scene pass
with the TSC and reports microseconds per frame over the PIT clock. On a QEMU
q35 boot (TCG, 1280x800, host shared with other builds):

- Desktop scene pass: ~26-35M TSC cycles per frame; 16-28 ms wall time per
  frame when the host is not starved, stretching to ~500 ms under host
  contention. Cycles per frame stayed stable across those windows, so the
  spread is host scheduling, not guest work.
- These are emulated-CPU figures. Real x86-64 hardware was not measured.

## Known gaps

- The compositor still owns the framebuffer, input decoding and window
  surfaces; this port does not change the OS.
- Software glass is an approximation, not a port of the WGSL shaders.
- Kernel-side frame cost has not been measured on Aegis64 hardware, and the
  host timing is noisy, so the numbers above are host measurements, not
  target guarantees.
- Text: no vertical writing, color emoji or monospace face
  (`TextStyle::mono` falls back to Inter). Bidi and complex-script shaping are
  handled by `unicode-bidi` and harfrust.
- Input: `KeyDecoder` decodes ASCII and ANSI escape sequences; non-ASCII UTF-8
  input bytes are not assembled into text events yet.
- Boot-core/handoff residency work from the driver plan is unrelated and
  unchanged.

## Credits

The upstream framework is rust-glass by Mohammad (MasterKPG),
<https://github.com/MasterKPG/rust-glass>. This port keeps the upstream API
and design; the kernel backend, software renderer and Aegis64 adapter are the
changes described above.
