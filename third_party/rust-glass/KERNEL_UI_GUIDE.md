# Using rust-glass inside a kernel

This guide covers the `kernel` build of rust-glass (the one Purple OS /
Aegis64 links) and the `purple-glass` adapter. The host build (`std`) keeps the
original winit/wgpu backend. This checkout is a kernel port of
[rust-glass](https://github.com/MasterKPG/rust-glass) by Mohammad (MasterKPG);
see the README and `PURPLE_PORT.md` for what changed.

## Building

```toml
[dependencies]
rust-glass = { path = "...", default-features = false, features = ["kernel"] }
purple-glass = { path = "..." }
```

For the Aegis64 target:

```sh
RUSTC_BOOTSTRAP=1 cargo check -p purple-glass \
  --target x86_64-unknown-none -Z build-std=core,alloc
```

The kernel must provide a global allocator (Aegis64 does, `src/mm/heap.rs`) and
its own panic handler - the libraries have none.

## The frame host

`purple_glass::PurpleGlass` owns a `rust_glass::Context` and a software
renderer. One instance per surface:

```rust
let mut host = PurpleGlass::new(width, height);
let mut target = SoftTarget { pixels, width, height, stride };
host.frame(&mut target, seconds, |ctx| {
    // draw with the normal rust-glass API
});
```

`pixels` is a `&mut [u32]` of ARGB8888 (`0xAARRGGBB`) - the compositor
`Surface` format. `stride` is in pixels.

## Drawing

Everything from the host build works, except window/clipboard/accessibility
integration:

- `ctx.painter(layer, clip)` for raw shapes, text, icons, glass and blur.
- `region(ctx, id, rect, |ui| ...)` / `Panel::new(id, rect).show(ctx, |ui| ...)`
  for widgets (`ui.button`, `ui.slider`, `ui.toggle`, `ui.add(...)`).
- Layouts and glyphs are cached between frames; keep the host alive.

Text needs a `TextEngine`, which `Context::new()` creates with the compiled-in
Inter faces. `ctx.text.layout(text, &TextStyle::new(12.0))` is what the widgets
call. The kernel backend shapes with harfrust and orders bidi runs with
`unicode-bidi`; vertical writing, color emoji and a monospace face are not
supported (`TextStyle::mono` falls back to Inter).

## Input

Feed the compositor's `[u32; 4]` records with `host.push_raw_event(raw)` or
translate them yourself and call `host.push_event(WindowEvent::...)`. Pointer
events carry absolute position and button bits; the host derives press and
release edges. Keyboard bytes are decoded from ASCII plus ANSI escape
sequences (arrows, Home/End/Page/Delete).

## Rendering modes

- **Strip (default):** the target covers exactly the UI's rectangle and the
  renderer clears it each frame. Use it for the top bar.
- **Overlay:** `host.renderer_mut().set_overlay(true)` keeps the host's pixels
  and draws translucent UI on top. Use it for floating panels over the live
  desktop.
- **Damage tracking:** on by default; only changed 32x32 tiles are redrawn.
  `set_full_redraw(true)` forces full redraws (needed when the backdrop under
  translucent UI can change without the draw list changing).

## Memory

The renderer keeps the previous frame for damage restore
(`width * height * 4` bytes), the glyph atlas (starts at 512x512 in kernel
builds, grows to 2048x2048) and scratch buffers. Aegis64's kernel heap is
32 MiB.

## Measurement

`src/ui/metrics.rs` in the kernel times surfaces with the TSC and prints
microseconds per frame to the serial console every few frames.
