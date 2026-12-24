//! Native Compositing Pipeline and Scene Graph Renderer for Aegis64.
//!
//! Pure compositor implementation:
//! 1. Root canvas background clear
//! 2. Window Z-order sorted frame & client surface pass
//! 3. Flicker-free hardware/software cursor overlay pass
//! 4. Damage-region blit of the composed frame to the linear framebuffer

use super::cursor::Cursor;
use super::surface::Surface;
use super::window::Window;

pub const COLOR_ROOT_CANVAS: u32 = 0xFF140824;

pub struct CompositorPipeline;

impl CompositorPipeline {
    /// Render the scene onto the target back-buffer surface
    pub fn render_scene(
        target: &mut Surface,
        windows: &[Option<Window>],
        cursor: &mut Cursor,
        animation_tick: u64,
        dock: &super::desktop::Dock,
        dock_lift: &[u8; super::desktop::DOCK_CAPACITY],
        panel: super::desktop::Panel,
    ) {
        if !target.is_valid() {
            return;
        }
        let metric_start = crate::ui::metrics::SCENE.begin();
        let started_ns = crate::drivers::pit::monotonic_nanos();

        // Pass 1: Background-only wallpaper fitted to the active display surface
        super::wallpaper::Wallpaper::render_to_surface(target);
        super::desktop::render_live_aurora_stars(target, animation_tick);
        super::desktop::render_desktop_widgets(target);

        // Pass 2: Render Windows in Z-Order (ascending: lowest Z first, highest on top)
        Self::render_windows(target, windows);

        // Pass 3: Desktop Shell Layers (Purple Bar & Purple Dock with mirror reflection)
        let active_title = windows
            .iter()
            .flatten()
            .find(|w| w.is_focused && w.is_visible && !w.is_minimized)
            .map(|w| w.title_str());
        super::desktop::render_desktop_shell(
            target,
            animation_tick,
            dock,
            dock_lift,
            windows,
            cursor,
            active_title,
            panel,
        );

        // Pass 4: Render Cursor Overlay on Top
        super::desktop::render_panel(target, panel, cursor, windows);
        #[cfg(feature = "dev-os")]
        Self::render_dev_watermark(target);
        cursor.draw(target);
        let elapsed_us =
            (crate::drivers::pit::monotonic_nanos().saturating_sub(started_ns) / 1_000)
                .min(u32::MAX as u64) as u32;
        super::motion::record_frame_time_us(elapsed_us);
        crate::ui::metrics::SCENE.end(metric_start);
    }

    /// DEV-OS ONLY: permanent bottom-right watermark. Draw-only — it
    /// is not a window, has no hit-test entry, and cannot block clicks
    /// or be removed by any guest-app/setting. Compiled out entirely
    /// of production kernels (no `dev-os` feature).
    #[cfg(feature = "dev-os")]
    pub fn render_dev_watermark(target: &mut Surface) {
        const TEXT: &str = "PurpleOS-Dev Build - For Dev use only";
        const MARGIN: usize = 10;
        let tw = crate::drivers::font::text_width(
            TEXT,
            crate::drivers::font::FontWeight::Regular,
        );
        let th = crate::drivers::font::DESKTOP_HEIGHT;
        if target.width <= tw + MARGIN * 2 || target.height <= th + MARGIN * 2 {
            return;
        }
        let x = target.width - tw - MARGIN * 2;
        let y = target.height - th - MARGIN * 2;
        target.fill_rect(
            super::surface::Rect::new(x as i32, y as i32, tw + MARGIN * 2, th + MARGIN * 2),
            0xC0141024,
        );
        target.draw_text(x + MARGIN, y + MARGIN, TEXT, 0xFFCDBCF5, 0, true);
    }

    /// Sort and render visible windows in ascending Z-order
    fn render_windows(target: &mut Surface, windows: &[Option<Window>]) {
        let mut indices = [0; super::window::MAX_WINDOWS];
        let mut count = 0;

        for (i, win_opt) in windows.iter().take(indices.len()).enumerate() {
            if let Some(win) = win_opt {
                if win.is_visible && !win.is_minimized {
                    indices[count] = i;
                    count += 1;
                }
            }
        }

        // Sort indices by window.z_order ascending (insertion sort)
        for i in 1..count {
            let mut j = i;
            while j > 0 {
                let idx_a = indices[j - 1];
                let idx_b = indices[j];
                let z_a = windows[idx_a].as_ref().map(|w| w.z_order).unwrap_or(0);
                let z_b = windows[idx_b].as_ref().map(|w| w.z_order).unwrap_or(0);
                if z_a > z_b {
                    indices.swap(j - 1, j);
                    j -= 1;
                } else {
                    break;
                }
            }
        }

        // Render each window from lowest to highest
        for &idx in &indices[..count] {
            if let Some(win) = &windows[idx] {
                win.render_decorations(target);
                win.render_content(target);
            }
        }
    }
}
