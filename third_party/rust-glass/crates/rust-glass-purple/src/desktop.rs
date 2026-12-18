//! The reference desktop shell, drawn entirely with rust-glass widgets.
//!
//! It follows the Purple OS composition: a 28 px top bar, an aurora
//! wallpaper, a capsule dock and glass windows. The palette is the system's:
//! deep plum surfaces, amethyst accent and electric cyan secondary.
//!
//! It is plain immediate-mode code with no kernel access, so it runs (and is
//! tested) anywhere the framework runs.

use alloc::format;
use alloc::string::String;

use rust_glass::color::Color;
use rust_glass::context::{Context, Id, Order};
use rust_glass::geometry::{vec2, Rect};
use rust_glass::material::Corner;
use rust_glass::prelude::*;
use rust_glass::widgets::panel::Panel;
use rust_glass::widgets::progress::ProgressBar;
use rust_glass::widgets::segmented::Segmented;
use rust_glass::widgets::text_edit::TextEdit;

/// Purple OS palette (ARGB sources in the compositor, converted to float).
pub mod palette {
    use rust_glass::color::Color;

    /// Deep plum desktop background.
    pub const BACKGROUND: Color = Color::rgb(0.055, 0.039, 0.078);
    /// Slightly lifted panel plum.
    pub const SURFACE: Color = Color::rgb(0.098, 0.067, 0.125);
    /// Primary vibrant amethyst.
    pub const AMETHYST: Color = Color::rgb(0.659, 0.333, 0.969);
    /// Electric cyan secondary.
    pub const CYAN: Color = Color::rgb(0.220, 0.741, 0.973);
    /// Primary text.
    pub const TEXT: Color = Color::rgb(0.94, 0.93, 0.96);
    /// Secondary text.
    pub const TEXT_DIM: Color = Color::rgb(0.62, 0.60, 0.68);
}

/// Pages of the desktop window.
const PAGES: [&str; 3] = ["Home", "Settings", "About"];

/// State of the desktop shell.
pub struct DesktopShell {
    /// Selected page.
    pub page: usize,
    /// Output volume, 0 to 1.
    pub volume: f32,
    /// Screen brightness, 0 to 1.
    pub brightness: f32,
    /// Wi-Fi switch.
    pub wifi: bool,
    /// Bluetooth switch.
    pub bluetooth: bool,
    /// Search field.
    pub search: String,
    /// Notes field.
    pub notes: String,
    /// Notification count shown in the bar.
    pub notifications: u32,
    /// Clock text, set by the host each frame (the kernel has the RTC).
    pub clock: String,
    /// Dock selection.
    pub dock: usize,
    /// The main window is open.
    pub window_open: bool,
}

impl Default for DesktopShell {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopShell {
    /// Creates the desktop with default settings.
    pub fn new() -> Self {
        Self {
            page: 0,
            volume: 0.6,
            brightness: 0.8,
            wifi: true,
            bluetooth: false,
            search: String::new(),
            notes: String::new(),
            notifications: 3,
            clock: String::from("--:--"),
            dock: 0,
            window_open: true,
        }
    }

    fn wallpaper(&self, ctx: &mut Context) {
        let screen = ctx.screen;
        let layer = ctx.layer(Id::new("purple wallpaper"), Order::Background);
        let mut p = ctx.painter(layer, screen);
        p.gradient(
            screen,
            Corner::Radius(0.0),
            palette::BACKGROUND,
            Color::rgb(0.10, 0.05, 0.17),
            vec2(0.2, 1.0),
        );
        // Aurora bands: faint amethyst and cyan glows.
        let a = Rect::from_center_size(
            vec2(screen.max.x * 0.25, screen.max.y * 0.2),
            vec2(screen.max.x, screen.max.y * 0.5),
        );
        p.fill(a, Corner::Capsule, palette::AMETHYST.fade(0.09));
        let b = Rect::from_center_size(
            vec2(screen.max.x * 0.8, screen.max.y * 0.75),
            vec2(screen.max.x * 0.8, screen.max.y * 0.4),
        );
        p.fill(b, Corner::Capsule, palette::CYAN.fade(0.05));
    }

    fn top_bar(&mut self, ctx: &mut Context) {
        let bar = Rect::from_min_size(Vec2::ZERO, vec2(ctx.screen.max.x, 28.0));
        Panel::new("purple bar", bar).padding(8.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.subheading("Purple OS");
                ui.caption("Aegis64");
                ui.horizontal_right(|ui| {
                    ui.secondary(&format!("{}", self.notifications));
                    ui.secondary(if self.wifi { "Wi-Fi" } else { "Offline" });
                    ui.secondary(&self.clock);
                });
            });
        });
    }

    fn dock(&mut self, ctx: &mut Context) {
        let screen = ctx.screen;
        let accent = ctx.theme.accent;
        let dock_w = (screen.max.x - 48.0).min(460.0);
        let dock =
            Rect::from_min_size(vec2((screen.max.x - dock_w) * 0.5, screen.max.y - 70.0), vec2(dock_w, 50.0));
        Panel::new("purple dock", dock).corner(Corner::Capsule).padding(8.0).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let items = [
                    (Icon::Home, "Home"),
                    (Icon::Folder, "Files"),
                    (Icon::Gear, "Settings"),
                    (Icon::Keyboard, "Terminal"),
                    (Icon::Music, "Music"),
                ];
                for (i, (icon, name)) in items.iter().enumerate() {
                    let b = Button::new(name).icon(*icon);
                    let b = if self.dock == i { b.tinted(accent) } else { b };
                    if ui.add(b).clicked() {
                        self.dock = i;
                    }
                }
            });
        });
    }

    fn main_window(&mut self, ctx: &mut Context) {
        if !self.window_open {
            return;
        }
        let screen = ctx.screen;
        let pos = vec2(32.0, 44.0);
        let width = (screen.max.x - 64.0).max(200.0);
        let open = &mut self.window_open;
        Window::new("System").pos(pos).width(width).open(open).show(ctx, |ui| {
            ui.heading("Purple OS");
            ui.add(Segmented::new(&mut self.page, &PAGES));
            ui.separator();
            match self.page {
                0 => {
                    ui.label("Search");
                    ui.add(TextEdit::new(&mut self.search).hint("Search the system").icon(Icon::Search));
                    ui.separator();
                    ui.label("Volume");
                    ui.slider(&mut self.volume, 0.0..=1.0);
                    ui.add(ProgressBar::new(self.volume).height(8.0));
                    ui.label("Brightness");
                    ui.slider(&mut self.brightness, 0.0..=1.0);
                    ui.add(ProgressBar::new(self.brightness).height(8.0));
                }
                1 => {
                    ui.add(Toggle::new(&mut self.wifi).label("Wi-Fi"));
                    ui.add(Toggle::new(&mut self.bluetooth).label("Bluetooth"));
                    ui.separator();
                    ui.label("Notes");
                    ui.add(TextEdit::new(&mut self.notes).hint("Write a note"));
                }
                _ => {
                    ui.label("rust-glass on Purple OS / Aegis64");
                    ui.secondary("Kernel desktop UI - software renderer");
                    ui.caption("ARGB8888 compositor surface");
                    ui.separator();
                    ui.label("Dock");
                    ui.secondary(&format!("selected: {}", self.dock));
                }
            }
        });
    }

    /// Draws the whole desktop for this frame.
    pub fn draw(&mut self, ctx: &mut Context) {
        self.wallpaper(ctx);
        self.top_bar(ctx);
        self.main_window(ctx);
        self.dock(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_glass::soft::{render_frame, SoftRenderer, SoftTarget};

    use crate::PurpleGlass;

    #[test]
    fn damaged_desktop_matches_full_redraw() {
        // Two hosts fed the same frames: one with damage tracking, one
        // forcing full redraws. Their final pixels must be identical.
        let (w, h) = (480usize, 320usize);
        let mut a = PurpleGlass::new(w, h);
        let mut b = PurpleGlass::new(w, h);
        b.renderer_mut().set_full_redraw(true);
        let mut px_a = alloc::vec![0u32; w * h];
        let mut px_b = alloc::vec![0u32; w * h];
        for i in 0..8 {
            let t = i as f64 / 60.0;
            let draw = |ctx: &mut Context| {
                let accent = ctx.theme.accent;
                let mut p = ctx.painter(0, ctx.screen);
                p.fill(
                    Rect::from_min_size(vec2(10.0 + i as f32 * 3.0, 10.0), vec2(40.0, 30.0)),
                    Corner::Radius(6.0),
                    accent,
                );
                p.fill(
                    Rect::from_min_size(vec2(100.0, 40.0), vec2(60.0, 20.0)),
                    Corner::Radius(4.0),
                    Color::rgb(0.2, 0.4, 0.8),
                );
            };
            {
                let mut ta = SoftTarget { pixels: &mut px_a, width: w, height: h, stride: w };
                a.frame(&mut ta, t, draw);
            }
            {
                let mut tb = SoftTarget { pixels: &mut px_b, width: w, height: h, stride: w };
                b.frame(&mut tb, t, draw);
            }
        }
        assert_eq!(px_a, px_b, "damaged frames must match full redraws");
    }

    #[test]
    fn desktop_draws_a_frame() {
        let mut shell = DesktopShell::new();
        let mut ctx = Context::new();
        let events = core::iter::empty().collect::<alloc::vec::Vec<_>>();
        ctx.begin_frame(vec2(480.0, 320.0), 1.0, 0.0, &events);
        shell.draw(&mut ctx);
        ctx.end_frame();
        let mut pixels = alloc::vec![0u32; 480 * 320];
        let mut target = SoftTarget { pixels: &mut pixels, width: 480, height: 320, stride: 480 };
        let mut r = SoftRenderer::new();
        render_frame(&mut ctx, &mut r, &mut target);
        // The wallpaper gradient covers the screen: every pixel is opaque.
        assert!(pixels.iter().all(|p| (p >> 24) & 0xFF == 0xFF));
        // Some pixels differ from the wallpaper: widgets were drawn.
        let first = pixels[0];
        assert!(pixels.iter().any(|p| *p != first));
    }
}
