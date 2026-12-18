//! Purple OS / Aegis64 adapter for the rust-glass kernel UI framework.
//!
//! This crate is the bridge between the framework's platform-neutral
//! [`Context`] and the Aegis64 desktop:
//!
//! - [`PurpleGlass`] owns a `Context` and a software renderer, decodes the
//!   compositor's raw window events (`[u32; 4]`) into framework input, runs
//!   one UI frame and rasterizes it into a 32-bit ARGB surface.
//! - [`purple_theme`] returns the system theme (dark, amethyst accent).
//! - [`desktop`] is the reference desktop shell built with the toolkit.
//!
//! Nothing here touches kernel globals: the kernel's compositor passes in its
//! surface and event queue (see the crate README for the wiring points).
//! Kernel drivers and the compositor remain the only owners of hardware.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::vec::Vec;

use rust_glass::color::Color;
use rust_glass::context::Context;
use rust_glass::geometry::{vec2, Vec2};
use rust_glass::input::{Event, Key, Modifiers};
use rust_glass::soft::{render_frame, SoftRenderer, SoftTarget};
use rust_glass::theme::Theme;

pub mod desktop;

/// Event kind: pointer motion/buttons/wheel. Payload `(x, y, detail)` with
/// `detail = buttons | wheel << 8`.
pub const EVENT_POINTER: u32 = 1;
/// Event kind: one cooked keyboard byte in the first payload word.
pub const EVENT_KEY: u32 = 2;
/// Event kind: focus gained/lost (`x != 0` = gained).
pub const EVENT_FOCUS: u32 = 3;
/// Event kind: the window was asked to close.
pub const EVENT_CLOSE: u32 = 4;
/// Event kind: the window was resized (`x` = width, `y` = height).
pub const EVENT_RESIZE: u32 = 5;
/// Event kind: the client event queue overflowed.
pub const EVENT_OVERFLOW: u32 = 6;

/// One decoded compositor window event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    /// Pointer state: absolute position, button bits and wheel delta.
    Pointer {
        /// X in client pixels.
        x: i32,
        /// Y in client pixels.
        y: i32,
        /// Button bits (bit0 left, bit1 right, bit2 middle).
        buttons: u8,
        /// Wheel delta, signed.
        wheel: i8,
    },
    /// One cooked keyboard byte.
    Key(u8),
    /// Window focus changed.
    Focus(bool),
    /// The window was asked to close.
    Close,
    /// The client area was resized, in pixels.
    Resize {
        /// New width.
        width: u32,
        /// New height.
        height: u32,
    },
    /// The event queue dropped events.
    Overflow,
}

impl WindowEvent {
    /// Decodes the compositor's `[kind, x, y, detail]` event record.
    pub fn from_raw(raw: [u32; 4]) -> Option<Self> {
        let [kind, x, y, detail] = raw;
        match kind {
            EVENT_POINTER => Some(WindowEvent::Pointer {
                x: x as i32,
                y: y as i32,
                buttons: (detail & 0xFF) as u8,
                wheel: (detail >> 8) as u8 as i8,
            }),
            EVENT_KEY => Some(WindowEvent::Key(x as u8)),
            EVENT_FOCUS => Some(WindowEvent::Focus(x != 0)),
            EVENT_CLOSE => Some(WindowEvent::Close),
            EVENT_RESIZE => Some(WindowEvent::Resize { width: x, height: y }),
            EVENT_OVERFLOW => Some(WindowEvent::Overflow),
            _ => None,
        }
    }
}

/// The system theme: dark appearance, amethyst accent, standard glass tint.
pub fn purple_theme() -> Theme {
    let mut theme = Theme::default();
    theme.dark = true;
    // Purple OS amethyst accent (0xFFA855F7).
    theme.accent = Color::rgb(0.659, 0.333, 0.969);
    theme
}

#[derive(PartialEq)]
enum EscState {
    None,
    Esc,
    Bracket,
    Param(u8),
}

/// Decodes the compositor's cooked keyboard bytes (ASCII plus ANSI escape
/// sequences for arrows, Home/End/Page/Delete) into framework events.
pub struct KeyDecoder {
    state: EscState,
    utf8: [u8; 4],
    utf8_len: usize,
}

impl Default for KeyDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyDecoder {
    /// Creates a decoder.
    pub const fn new() -> Self {
        Self { state: EscState::None, utf8: [0; 4], utf8_len: 0 }
    }

    /// Decodes `byte`, appending any resulting events to `out`.
    pub fn feed(&mut self, byte: u8, out: &mut Vec<Event>) {
        if self.state != EscState::None {
            self.feed_escape(byte, out);
            return;
        }
        match byte {
            0x1b => self.state = EscState::Esc,
            b'\r' | b'\n' => out.push(Event::Key(Key::Enter)),
            b'\t' => out.push(Event::Key(Key::Tab)),
            0x08 => out.push(Event::Key(Key::Backspace)),
            0x7f => out.push(Event::Key(Key::Delete)),
            0x00 => self.push_ctrl(Key::Space, out),
            0x01..=0x1a | 0x1c..=0x1f => {
                let c = match byte {
                    0x1c => '\\',
                    0x1d => ']',
                    0x1e => '^',
                    0x1f => '_',
                    _ => (b'a' + byte - 1) as char,
                };
                self.push_ctrl(Key::Char(c), out);
            }
            0x20..=0x7e => {
                let c = byte as char;
                // Space is a named key: widgets activate on Key::Space.
                let key = if c == ' ' { Key::Space } else { Key::Char(c.to_ascii_lowercase()) };
                out.push(Event::Key(key));
                out.push(Event::Text(alloc::string::String::from(c)));
            }
            _ => self.feed_utf8(byte, out),
        }
    }

    /// Emits a Control-modified key. Cooked terminal bytes carry no modifier
    /// state, so it is spelled out around the key and then cleared.
    fn push_ctrl(&self, key: Key, out: &mut Vec<Event>) {
        out.push(Event::Modifiers(Modifiers {
            ctrl: true,
            // The core host uses Command on macOS and Control elsewhere.
            command: cfg!(not(target_os = "macos")),
            ..Modifiers::default()
        }));
        out.push(Event::Key(key));
        out.push(Event::Modifiers(Modifiers::default()));
    }

    fn feed_utf8(&mut self, byte: u8, out: &mut Vec<Event>) {
        if self.utf8_len > 0 {
            let expected = match self.utf8[0] {
                0xC2..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF4 => 4,
                _ => 0,
            };
            if byte & 0xC0 == 0x80 && self.utf8_len < expected {
                self.utf8[self.utf8_len] = byte;
                self.utf8_len += 1;
                if self.utf8_len == expected {
                    if let Ok(s) = core::str::from_utf8(&self.utf8[..expected]) {
                        if let Some(c) = s.chars().next() {
                            let key = c.to_lowercase().next().unwrap_or(c);
                            out.push(Event::Key(Key::Char(key)));
                            out.push(Event::Text(alloc::string::String::from(s)));
                        }
                    }
                    self.utf8_len = 0;
                }
                return;
            }
            // Invalid continuation: drop the partial sequence and retry.
            self.utf8_len = 0;
        }
        if matches!(byte, 0xC2..=0xDF | 0xE0..=0xEF | 0xF0..=0xF4) {
            self.utf8[0] = byte;
            self.utf8_len = 1;
        }
    }

    fn feed_escape(&mut self, byte: u8, out: &mut Vec<Event>) {
        match self.state {
            EscState::Esc => {
                self.state = if byte == b'[' { EscState::Bracket } else { EscState::None };
            }
            EscState::Bracket => match byte {
                b'A' => {
                    out.push(Event::Key(Key::Up));
                    self.state = EscState::None;
                }
                b'B' => {
                    out.push(Event::Key(Key::Down));
                    self.state = EscState::None;
                }
                b'C' => {
                    out.push(Event::Key(Key::Right));
                    self.state = EscState::None;
                }
                b'D' => {
                    out.push(Event::Key(Key::Left));
                    self.state = EscState::None;
                }
                b'H' => {
                    out.push(Event::Key(Key::Home));
                    self.state = EscState::None;
                }
                b'F' => {
                    out.push(Event::Key(Key::End));
                    self.state = EscState::None;
                }
                b'0'..=b'9' => self.state = EscState::Param(byte - b'0'),
                _ => self.state = EscState::None,
            },
            EscState::Param(n) => {
                if byte == b'~' {
                    let key = match n {
                        1 | 7 => Some(Key::Home),
                        2 => None,
                        3 => Some(Key::Delete),
                        4 | 8 => Some(Key::End),
                        5 => Some(Key::PageUp),
                        6 => Some(Key::PageDown),
                        _ => None,
                    };
                    if let Some(k) = key {
                        out.push(Event::Key(k));
                    }
                }
                self.state = EscState::None;
            }
            EscState::None => {}
        }
    }
}

/// One Aegis64 desktop UI host.
///
/// Feed it the compositor's window events and call [`PurpleGlass::frame`]
/// whenever the desktop is dirty. It keeps widget state, layout caches and the
/// glyph atlas between frames.
pub struct PurpleGlass {
    ctx: Context,
    renderer: SoftRenderer,
    keys: KeyDecoder,
    events: Vec<Event>,
    last_buttons: u8,
    pointer: Vec2,
    /// The window was asked to close and the embedder has not taken it yet.
    close_requested: bool,
    /// The event queue overflowed and the embedder has not taken it yet.
    overflowed: bool,
    /// Logical size of the desktop in points.
    pub size: Vec2,
    /// Pixels per point (the desktop currently uses 1).
    pub ppp: f32,
}

impl PurpleGlass {
    /// Creates a host for a `width` x `height` pixel desktop.
    pub fn new(width: usize, height: usize) -> Self {
        let mut ctx = Context::new();
        ctx.theme = purple_theme();
        Self {
            ctx,
            renderer: SoftRenderer::new(),
            keys: KeyDecoder::new(),
            events: Vec::new(),
            last_buttons: 0,
            pointer: Vec2::ZERO,
            close_requested: false,
            overflowed: false,
            size: vec2(width as f32, height as f32),
            ppp: 1.0,
        }
    }

    /// The UI context of the last frame.
    pub fn context(&self) -> &Context {
        &self.ctx
    }

    /// The UI context, to change theme or settings between frames.
    pub fn context_mut(&mut self) -> &mut Context {
        &mut self.ctx
    }

    /// The software renderer, for diagnostics and differential tests.
    pub fn renderer_mut(&mut self) -> &mut SoftRenderer {
        &mut self.renderer
    }

    /// Host commands the embedder must handle (copy, open url, hide...).
    pub fn take_host_commands(&mut self) -> Vec<rust_glass::context::HostCommand> {
        core::mem::take(&mut self.ctx.host_commands)
    }

    /// Whether the last frame asked for another frame (animation running).
    pub fn wants_repaint(&self) -> bool {
        self.ctx.wants_repaint()
    }

    /// Seconds until the next frame the UI wants, if it scheduled one.
    pub fn repaint_deadline(&self) -> Option<f64> {
        self.ctx.repaint_deadline()
    }

    /// Whether the window was asked to close since the last
    /// [`Self::take_close_requested`].
    pub fn close_requested(&self) -> bool {
        self.close_requested
    }

    /// Takes the close request, clearing it.
    pub fn take_close_requested(&mut self) -> bool {
        core::mem::take(&mut self.close_requested)
    }

    /// Whether the event queue overflowed since the last [`Self::take_overflow`].
    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    /// Takes the overflow flag, clearing it. Input may have been lost: ask the
    /// compositor for the current pointer and focus state when it is set.
    pub fn take_overflow(&mut self) -> bool {
        core::mem::take(&mut self.overflowed)
    }

    /// Feeds one raw compositor event record.
    pub fn push_raw_event(&mut self, raw: [u32; 4]) {
        if let Some(ev) = WindowEvent::from_raw(raw) {
            self.push_event(ev);
        }
    }

    /// Feeds one decoded window event.
    pub fn push_event(&mut self, ev: WindowEvent) {
        match ev {
            WindowEvent::Pointer { x, y, buttons, wheel } => {
                let pos = vec2(x as f32, y as f32) / self.ppp;
                self.pointer = pos;
                self.events.push(Event::PointerMoved(pos));
                let pressed = buttons & !self.last_buttons;
                let released = self.last_buttons & !buttons;
                if pressed & 1 != 0 {
                    self.events.push(Event::PointerDown);
                }
                if released & 1 != 0 {
                    self.events.push(Event::PointerUp);
                }
                if pressed & 2 != 0 {
                    self.events.push(Event::SecondaryDown);
                }
                if wheel != 0 {
                    self.events.push(Event::Scroll(vec2(0.0, -(wheel as f32) * 56.0)));
                }
                self.last_buttons = buttons;
            }
            WindowEvent::Key(b) => self.keys.feed(b, &mut self.events),
            WindowEvent::Focus(on) => self.events.push(Event::Focus(on)),
            WindowEvent::Resize { width, height } => {
                self.size = vec2(width as f32, height as f32) / self.ppp;
            }
            WindowEvent::Close => self.close_requested = true,
            WindowEvent::Overflow => {
                // Dropped bytes can leave a half-decoded escape or UTF-8
                // sequence behind; start the decoder clean.
                self.keys = KeyDecoder::new();
                self.overflowed = true;
            }
        }
    }

    /// Runs one frame: begins it, calls `draw`, ends it and renders into
    /// `target`. `time` is seconds since boot. `draw` runs again, without
    /// replaying the input, when widgets ask for a relayout.
    pub fn frame(&mut self, target: &mut SoftTarget, time: f64, mut draw: impl FnMut(&mut Context)) {
        self.size = vec2(target.width as f32, target.height as f32) / self.ppp;
        let events = core::mem::take(&mut self.events);
        self.ctx.begin_frame(self.size, self.ppp, time, &events);
        draw(&mut self.ctx);
        self.ctx.end_frame();
        // Mirror the core host: rerun a bounded number of passes when sizes
        // used for layout were guesses.
        let mut tries = 0;
        while self.ctx.wants_relayout() && tries < 3 {
            tries += 1;
            self.ctx.begin_frame(self.size, self.ppp, time, &[]);
            draw(&mut self.ctx);
            self.ctx.end_frame();
        }
        if self.ctx.wants_relayout() {
            self.ctx.request_repaint();
        }
        render_frame(&mut self.ctx, &mut self.renderer, target);
    }
}

/// A function to call with the host and the elapsed time, for embedders that
/// want a single entry point.
pub fn run_frame(
    host: &mut PurpleGlass,
    pixels: &mut [u32],
    width: usize,
    height: usize,
    stride: usize,
    time: f64,
    draw: impl FnMut(&mut Context),
) {
    let mut target = SoftTarget { pixels, width, height, stride };
    host.frame(&mut target, time, draw);
}

/// Where a desktop host is wired into the Aegis64 kernel (documentation for
/// the eventual integration; nothing is applied by this crate):
///
/// 1. `src/compositor/mod.rs`: keep a `purple_glass::PurpleGlass` next to
///    `CompositorEngine` and hand it the back buffer as a [`SoftTarget`]
///    (`width`, `height`, `stride`, `pixels` from `Surface`).
/// 2. `src/compositor/client.rs`: forward the focused window's
///    `[u32; 4]` events with [`PurpleGlass::push_raw_event`].
/// 3. `src/compositor/pipeline.rs`: replace the hand-drawn desktop/bar/dock
///    rendering with [`desktop::DesktopShell::draw`].
/// 4. `src/kernel/shell.rs`: call [`PurpleGlass::frame`] from
///    `compositor::service()` at the compositor tick.
///
/// The kernel keeps ownership of the framebuffer, input decoding and window
/// surfaces; this crate only produces pixels for the back buffer.
pub const KERNEL_WIRING: () = ();

#[cfg(test)]
mod tests {
    use super::*;
    use rust_glass::geometry::vec2;
    use rust_glass::text::{TextAlign, TextStyle, Weight};

    #[test]
    fn key_decoder_handles_ascii_and_arrows() {
        let mut d = KeyDecoder::new();
        let mut out = Vec::new();
        d.feed(b'a', &mut out);
        assert!(matches!(out[0], Event::Key(Key::Char('a'))));
        out.clear();
        for b in b"\x1b[A" {
            d.feed(*b, &mut out);
        }
        assert!(matches!(out[0], Event::Key(Key::Up)));
        out.clear();
        for b in b"\x1b[3~" {
            d.feed(*b, &mut out);
        }
        assert!(matches!(out[0], Event::Key(Key::Delete)));
    }

    #[test]
    fn key_decoder_handles_utf8_space_and_control() {
        let mut d = KeyDecoder::new();
        let mut out = Vec::new();
        for b in "é".as_bytes() {
            d.feed(*b, &mut out);
        }
        assert!(matches!(out[0], Event::Key(Key::Char('é'))));
        assert!(matches!(&out[1], Event::Text(t) if t.as_str() == "é"));

        out.clear();
        d.feed(b' ', &mut out);
        assert!(matches!(out[0], Event::Key(Key::Space)));
        assert!(matches!(&out[1], Event::Text(t) if t.as_str() == " "));

        out.clear();
        d.feed(0x03, &mut out); // Ctrl+C
        assert!(matches!(out[0], Event::Modifiers(m) if m.ctrl));
        assert!(matches!(out[1], Event::Key(Key::Char('c'))));
        assert!(matches!(out[2], Event::Modifiers(m) if !m.ctrl));
    }

    #[test]
    fn close_and_overflow_are_reported() {
        let mut h = PurpleGlass::new(64, 64);
        h.push_event(WindowEvent::Close);
        assert!(h.close_requested());
        assert!(h.take_close_requested());
        assert!(!h.close_requested());
        h.push_event(WindowEvent::Overflow);
        assert!(h.overflowed());
        assert!(h.take_overflow());
        assert!(!h.overflowed());
    }

    #[test]
    fn window_events_decode() {
        assert!(matches!(
            WindowEvent::from_raw([EVENT_POINTER, 10, 20, 1 | (2 << 8)]),
            Some(WindowEvent::Pointer { x: 10, y: 20, buttons: 1, wheel: 2 })
        ));
        assert!(matches!(
            WindowEvent::from_raw([EVENT_KEY, b'q' as u32, 0, 0]),
            Some(WindowEvent::Key(b'q'))
        ));
        assert!(WindowEvent::from_raw([99, 0, 0, 0]).is_none());
    }

    #[test]
    fn text_layout_metrics() {
        let mut t = rust_glass::text::TextEngine::new();
        let style = TextStyle::new(12.0);
        let l = t.layout("Hello", &style);
        assert!(l.size.x > 0.0 && l.size.y > 0.0);
        let (x0, top, height) = l.caret(0);
        assert_eq!((x0, top), (0.0, 0.0));
        assert!(height > 0.0);
        let (x1, _, _) = l.caret(5);
        assert!(x1 > 0.0);
        assert_eq!(l.hit(vec2(x1 + 100.0, 1.0)), 5);
    }

    #[test]
    fn text_rasterizes_to_pixels() {
        use rust_glass::context::{Id, Order};
        use rust_glass::geometry::Rect;
        use rust_glass::material::Corner;
        use rust_glass::soft::{render_frame, SoftRenderer, SoftTarget};
        let (w, h) = (200usize, 60usize);
        let mut ctx = Context::new();
        let events = Vec::new();
        ctx.begin_frame(vec2(w as f32, h as f32), 1.0, 0.0, &events);
        let layout = ctx.text.layout("Purple OS", &TextStyle::new(14.0));
        let layer = ctx.layer(Id::new("t"), Order::Content);
        let mut p = ctx.painter(layer, ctx.screen);
        p.text(vec2(8.0, 20.0), &layout, rust_glass::Color::rgb(1.0, 1.0, 1.0));
        ctx.end_frame();
        let mut px = alloc::vec![0u32; w * h];
        let mut target = SoftTarget { pixels: &mut px, width: w, height: h, stride: w };
        let mut r = SoftRenderer::new();
        render_frame(&mut ctx, &mut r, &mut target);
        let bright = px.iter().filter(|p| (**p >> 16 & 0xFF) > 180).count();
        assert!(bright > 20, "text must rasterize, bright={bright}");
    }

    #[test]
    fn text_wraps_and_aligns() {
        let mut t = rust_glass::text::TextEngine::new();
        let one = t.layout("one two three four", &TextStyle::new(12.0));
        let wrapped = t.layout("one two three four", &TextStyle::new(12.0).wrap(30.0));
        assert!(wrapped.size.y > one.size.y, "wrapping must add lines");
        let centered = t.layout("hi", &TextStyle::new(12.0).wrap(100.0).align(TextAlign::Center));
        assert!(centered.caret(0).0 > 0.0, "centered text starts right of the edge");
    }

    #[test]
    fn complex_scripts_shape() {
        let mut t = rust_glass::text::TextEngine::new();
        // Arabic (contextual joining, RTL) and Devanagari (reordering).
        for sample in ["مرحبا بالعالم", "नमस्ते दुनिया"] {
            let l = t.layout(sample, &TextStyle::new(14.0));
            assert!(l.size.x > 0.0, "{sample} must lay out with a width");
            assert!(l.size.y > 0.0);
            // Both horizontal edges map to text endpoints, in one order or
            // the other depending on the base direction.
            let left = l.hit(vec2(-10.0, 1.0));
            let right = l.hit(vec2(l.size.x + 10.0, 1.0));
            assert_ne!(left, right);
            assert!(left <= sample.len() && right <= sample.len());
            // Clusters may be reordered for Indic scripts, so only the far
            // ends are guaranteed: the edges differ and stay in range.
            let (x_end, _, _) = l.caret(sample.len());
            assert!(x_end >= 0.0);
        }
    }

    #[test]
    fn bidi_runs_are_ordered_visually() {
        let mut t = rust_glass::text::TextEngine::new();
        let mixed = "abc אבג";
        let l = t.layout(mixed, &TextStyle::new(14.0));
        // Stops are in ascending byte order for the caret code.
        let (x_abc, _, _) = l.caret(3);
        let (x_hebrew, _, _) = l.caret(4);
        assert!(x_hebrew >= x_abc, "RTL run sits after the LTR text: {x_hebrew} >= {x_abc}");
        // A pure RTL line puts the caret of byte 0 on the right.
        let rtl = t.layout("אבג", &TextStyle::new(14.0));
        assert!(rtl.caret(0).0 > rtl.caret(3).0, "byte 0 caret is rightmost in RTL");
    }

    #[test]
    fn unicode_without_a_font_does_not_panic() {
        let mut t = rust_glass::text::TextEngine::new();
        // No color emoji font is embedded; layout must degrade, not crash.
        let l = t.layout("ok 😀 done", &TextStyle::new(12.0));
        assert!(l.size.x > 0.0);
    }

    #[test]
    fn text_weights_and_fallback_faces_load() {
        let mut t = rust_glass::text::TextEngine::new();
        let bold = t.layout("Bold", &TextStyle::new(14.0).weight(Weight::Bold));
        assert!(bold.size.x > 0.0);
        // Adding a face must not break layout.
        t.add_font(include_bytes!("../../rust-glass/assets/Inter-Bold.ttf").to_vec());
        let after = t.layout("Bold", &TextStyle::new(14.0).weight(Weight::Bold));
        assert!(after.size.x > 0.0);
    }
}
