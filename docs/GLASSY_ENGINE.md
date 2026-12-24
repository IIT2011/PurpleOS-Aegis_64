# Glassy Engine

Glassy Engine is Purple OS / Aegis64's native liquid-glass material,
interaction and animation engine. It is a hardware-independent Rust subsystem
inside the kernel tree (`src/glassy/`), initialized by the compositor and
driven once per desktop frame.

It is not a collection of animation scripts: every visual behaviour shares one
clock, one material registry, one surface store, one render abstraction and
one accessibility model.

## Source layout

| Path | Contents |
| --- | --- |
| `src/glassy/mod.rs` | `GlassyEngine` coordinator, lifecycle, `Subengine` interface, descriptor registry, frame pipeline, render-list assembly |
| `src/glassy/time.rs` | Shared frame clock with fixed-step accumulation |
| `src/glassy/math.rs` | `Vec2`, `Rect`, `Color`, easing curves and no_std float math |
| `src/glassy/types.rs` | Stable identifiers and orientation types |
| `src/glassy/frame.rs` | `FrameInput`, immutable `FrameContext`, shared cross-subengine state |
| `src/glassy/config.rs` | Validated configuration and the five profiles |
| `src/glassy/material.rs` | Material data model, eight presets, bounded registry, interpolation |
| `src/glassy/surface.rs` | `GlassSurface`, ownership rules, bounded `SurfaceStore`, integrity audit |
| `src/glassy/render.rs` | Capability discovery, fallback tiers, backend-neutral commands, backend trait |
| `src/glassy/context.rs` | The restricted `EngineContext` handed to subengines |
| `src/glassy/events.rs` | Bounded engine event queue |
| `src/glassy/diagnostics.rs` | Bounded diagnostics and counters |
| `src/glassy/limits.rs` | Compile-time resource bounds |
| `src/glassy/integration.rs` | `GlassyHost` / `GlassySession` host boundary and a headless host |
| `src/glassy/api.rs` | Developer-facing builder and facade |
| `src/glassy/subengines/` | The sixteen subengines |
| `assets/glassy/` | Installed runtime data (`/System/Core/GlassyEngine/`) |

## Coordinator

`GlassyEngine` owns every shared resource:

- configuration (`GlassyConfig`), re-validated on every change;
- the shared clock (`EngineClock`);
- the material registry and surface store;
- the render list, shared frame state, event queue and diagnostics;
- the render capabilities reported by the active backend;
- the sixteen subengines and their degraded flags.

The lifecycle is explicit: `Uninitialized -> Initializing -> Ready ->
Running -> Suspended`, with `Recovering` and `ShuttingDown` transitions. A
subengine that fails to initialize is marked degraded and skipped; the rest of
the desktop keeps running. `init()` never panics on bad configuration.

## Frame pipeline

Each `GlassyEngine::frame` call:

1. advances the shared clock and computes one immutable `FrameContext`
   (time, delta, fixed steps, display, pointer, focus, active window,
   capabilities, effective accessibility settings);
2. resets per-frame books (shared state, render list, events, diagnostics,
   per-surface computed visuals);
3. runs subengines in a fixed phase order;
4. assembles the render list from resolved surfaces;
5. updates counters and returns a `FrameSummary`.

Subengines communicate only through `EngineContext` and the explicitly
ordered `SharedFrameState`. No subengine holds a reference to another.

| Phase | Subengines |
| --- | --- |
| Input | Pointer |
| Interaction | Focus, Dock, Magnification |
| Simulation | Spring, Motion, Window Physics, Transition, Morphing |
| Material | Material |
| Visual | Refraction, Lighting, Reflection |
| Ambient | Idle, Particle |
| Output | Accessibility |

## Materials

`GlassMaterial` is data: tint, opacity, blur, refraction, distortion scale,
curvature, edge thickness, highlight, reflection, specular, saturation,
brightness, internal gradient, Fresnel response and shadow parameters.

Built-in presets: Clear, Frosted, Violet, Deep Purple, Crystal, Dark Smoked,
Soft Lavender and High-Contrast glass. Every field is clamped; transitions
snapshot the currently resolved material, so retargeting mid-transition never
jumps. `MaterialRegistry` is bounded (64 entries) and built-ins are immutable.

Applications never provide shader code - they request a material by handle or
name and the Material subengine resolves it into a `MaterialSample`.

## Surfaces

`GlassSurface` is the reusable object attached to windows, panels, toolbars,
dock backgrounds, menus, dialogs, notification cards, controls and overlays.

Each surface owns a stable `SurfaceId`, geometry, corner radii, material
attachment, interaction state, focus state, animation state, parent link,
z-order and computed visual values. `SurfaceStore` enforces:

- bounded count (configuration, hard maximum 1024);
- finite, non-empty geometry within dimension and coordinate limits;
- parent/child acyclicity and a maximum nesting depth of 8;
- subtree destruction with ownership checks;
- a full integrity `audit()` (invalid geometry, cycles, depth, orphans).

Nested surfaces are clipped to their parent during render-list assembly; a
child never recursively renders its parent.

## Rendering abstraction

`RenderCapabilities` describes what a backend can actually do (background
sampling, blur, shaders, distortion, dynamic lighting, reflections,
transparency, offscreen targets, compositing). Capabilities are sanitized:
an effect that requires shaders can never be reported as supported when
shaders are absent.

Four fallback tiers are defined:

1. **Full Glass** - refraction, blur, dynamic lighting, reflections.
2. **Standard Glass** - blur, transparency, highlights, simplified reflections.
3. **Lightweight Glass** - transparency, gradients, simplified borders.
4. **Reduced Effects** - simple translucent surfaces, minimal animation.

Layout and hit testing are preserved at every tier. `EffectResolution`
reports whether an effect is active and which capability was missing, so a
subengine never pretends an unsupported effect ran.

Subengines emit `RenderCommand`s (glass, fill, stroke, blur, highlight,
reflection band, shadow, distort, particle, clip). `RenderList` is bounded and
allocation-reusing. `RenderBackend` is implemented at the integration boundary
(the compositor today, a GPU service later); the engine core never talks to a
GPU API.

## Compositor integration

`src/compositor/glassy_bridge.rs` owns the compositor's `GlassyEngine`:

- it initializes the engine against `RenderCapabilities::SOFTWARE` (the honest
  capability set of the current CPU compositor - no shader, distortion or
  dynamic-lighting claims);
- it mirrors the dock and focused window as glass surfaces;
- it feeds pointer, focus, active-window, display and accessibility state each
  frame;
- the dock lift array consumed by the existing dock renderer now comes from
  the Glassy dock engine (magnification wave, neighbour influence, spring
  smoothing, reduced-motion handling), with the legacy updater as fallback if
  the engine is unavailable.

The compositor remains the owner of window management, framebuffer damage and
presentation. Glassy does not create a second window manager.

## Developer API

`src/glassy/api.rs` exposes a builder and a bound facade:

```rust
let mut api = engine.api();
let surface = api.spawn(
    GlassBuilder::new(GlassMaterial::violet_glass())
        .kind(SurfaceKind::Panel)
        .geometry(Rect::new(40.0, 40.0, 320.0, 180.0))
        .enable_idle_effects()
        .enable_pointer_response()
        .build(),
)?;
api.enable_focus_feedback(surface, true);
api.set_material_preset(surface, MaterialPreset::Crystal, 240.0);
```

Every request is validated; invalid geometry or exhausted resources return an
error instead of panicking the compositor.

## Configuration and profiles

`GlassyConfig` is parsed from a bounded key/value document
(`/System/Core/GlassyEngine/Configuration/glassy.conf`). Values are clamped,
unknown keys ignored and malformed lines counted - configuration can never
crash the engine.

Profiles: **Cinematic**, **Balanced** (default), **Lightweight**, **Power
Saving** and **Reduced Motion**. Profile files are installed under
`/System/Core/GlassyEngine/Profiles/`.

## Accessibility

Accessibility is part of the pipeline, not a late patch:

- reduced motion genuinely removes decorative motion (idle, magnification,
  particles, transitions) while preserving functional layout and hit testing;
- reduced refraction and reduced transparency force documented fallbacks;
- high contrast raises opacity, border and indicator widths and reduces blur;
- text-bearing surfaces are capped below the readable-refraction limit and
  repaired toward a WCAG AA contrast target;
- focus feedback is never color-only: indicator width and border width change
  together with color.

## Performance and resources

- one shared clock and fixed simulation timestep;
- bounded surfaces, materials, animations, particles, lights, morphs,
  transitions and events;
- allocation reuse in per-frame paths (`RenderList`, event queue, animation
  vector retain, particle vector);
- per-effect quality scaling from the active profile;
- background frames stop ambient work and particle spawning;
- idle ambience fades out smoothly on interaction instead of resetting.

## Error handling and security

Application-provided values (geometry, material parameters, animation
targets, surface sizes) are always clamped and validated. Surface ownership is
checked. The material registry is isolated from rendering resources.
Subengine failures degrade rather than abort. Rendering errors are returned to
the host, which owns recovery.

## Hardware dependencies and remaining work

- The current compositor is CPU-rendered. Refraction, distortion and dynamic
  lighting resolve to documented fallbacks until a backend reports those
  capabilities; the architecture does not change when one does.
- GPU drivers (`src/drivers/intel_gpu.rs`, `src/drivers/gpu_ring.rs`,
  Aegis3D) are under active development by other workstreams. Glassy does not
  touch them and does not assume acceleration.
- The desktop chrome is still drawn by rust-glass (`third_party/rust-glass`,
  `src/ui/`); that project is untouched. The first chrome migration is the
  dock surface: its material is resolved by Glassy and its lift/launch motion
  is driven by the Glassy dock engine, with the legacy path kept as fallback.
  Migrating the remaining chrome (top bar, window frames, panels) is a later,
  coordinated change.
- Window dragging now runs through `WindowPhysicsEngine` (elastic follow,
  edge clamping, interruptible retargeting). The compositor still owns window
  snapping and damage tracking.
- Dock launch bounce is owned by the Glassy dock spring. The panel
  open/close timeline still lives in the compositor's panel state machine;
  the Transition engine is available for a coordinated migration.
- Ring-3 applications can query resolved Glassy material, capability and
  profile data through GUI ABI call `0x1120` (`SYS_GLASSY_QUERY`). Creating
  Glassy surfaces from Ring 3 would require a further ABI extension.
- No runtime, QEMU or hardware validation was performed for this
  implementation, per the assignment's testing restriction. All behaviour
  documented here is static design, not measured on hardware.

## 2026-12-19 integration refinements

- `GlassyDesktop::new` now disables the engine render list
  (`set_render_enabled(false)`): rust-glass still draws desktop chrome, and
  Glassy consumes the dock lift, launch bounce and resolved dock colors
  instead of submitting commands. A future Glassy backend re-enables it.
- Dock layout hands the engine a rect 3 px higher so the Glassy band, the
  40 px dock glyphs and the hit region align; dock items now carry real slot
  ids and pinned state derived from the launcher pins.
- Config, material, morphing, transition, surface and host paths refined
  (16 files, +486/−126). Compile-verified with
  `cargo check --target x86_64-unknown-none`; no runtime validation.

## 2026-12-24 toggle, first-run choice, and Glassy OFF fast paths

- Persistent `desktop.glassy` preference (`"1"` / `"0"`, default on) added
  in `src/kernel/preferences.rs` (`glassy_enabled()`, `set_glassy_enabled()`).
- First-run PIN enrollment transitions to `AuthMode::GlassySetup`
  (`src/kernel/desktop_lock.rs`, `src/ui/lock.rs`,
  `src/compositor/lock_screen.rs`) so users choose **Enable (1)** or
  **Disable (2)** before entering the desktop.
- Purple Settings (`purple-settings/src/ui.rs` in the applications repo)
  exposes a **Glassy Engine (Effects & Springs)** toggle backed by
  `desktop.glassy`.
- **Glassy OFF** bypasses `GlassyDesktop::frame()`, clears published dock
  chrome (`glassy_bridge::clear_dock_chrome()`), skips `render_drop_shadow()`,
  `frost_backdrop()`, twinkling stars, and dock reflections, uses
  `flat_rounded_rect()` (`src/ui/glass.rs`), and renders the top bar with
  `render_flat()` (`src/ui/bar.rs`, `shell_icon` Wi-Fi/Settings + speaker
  glyph), cutting full-scene desktop repaints from `~36.0 ms` (~27.8 FPS)
  to **`~1.59 ms`** (~629 FPS CPU headroom) in QEMU.
- **Glassy ON** drop shadows (`src/compositor/blend.rs`) now use smooth
  Euclidean rounded falloff instead of square corners.

## 2026-12-25 app compositing optimizations

- **Pass 1 (QEMU TCG `1280x800`, Purple Settings open):** SWAR
  `blend_pixels_coverage`, `X_WEIGHTS` LUT (`blend.rs`),
  `blend_row_const` (`window.rs`), and inline SWAR `Surface::blit`
  (`surface.rs`) lowered frame time from `18.01-19.11 ms` (avg
  `18.50 ms` / `54.0 FPS`) to **`13.86-16.40 ms`** (avg `15.49 ms` /
  `64.6 FPS`).
- **Pass 2 (compile-verified, not yet re-booted in QEMU):** added
  `avg_pixel`, `interpolate_rgb_256`, `frost_backdrop_tinted` (fuses
  tint onto the `80x36` grid with vertical pre-interpolation and 8.8
  fixed-point accumulation), and `Surface::blit_over_opaque`;
  `window.rs` uses `frost_backdrop_tinted(..., 0x76130C1F)` and
  `blit_over_opaque`.
