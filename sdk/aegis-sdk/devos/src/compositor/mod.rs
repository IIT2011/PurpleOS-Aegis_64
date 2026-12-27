//! PurpleOS Aegis64 Native Window Server and Framebuffer Compositor Subsystem.
//!
//! Features:
//! - Multi-window desktop environment with dynamic Z-ordering and clipping
//! - RAM back-buffer compositing with damage-region blits to the linear framebuffer
//! - Flicker-free software mouse pointer with background save/restore
//! - Soft Porter-Duff alpha blended drop shadows and modern vertical titlebar gradients
//! - Real-time window dragging, focus management, and titlebar control buttons
//! - Character device interface at `/dev/compositor` and `/dev/fb0`
//! - Seeded system desktop configuration at `/System/Configuration/desktop.cfg`
//! - Per-user desktop preferences at `$HOME/desktop.prefs`
//! - Pure Rust `#![no_std]` implementation with zero external crates

pub mod aegis3d;
pub mod app_catalog;
pub mod blend;
pub mod client;
pub mod cursor;
pub mod desktop;
pub mod glassy_bridge;
pub mod icons;
pub mod lock_screen;
pub mod motion;
pub mod pipeline;
pub mod surface;
pub mod wallpaper;
pub mod window;

pub use cursor::Cursor;
pub use desktop::DesktopAction;
pub use pipeline::CompositorPipeline;
pub use surface::{DamageList, DamageTracker, Rect, Surface};
pub use wallpaper::Wallpaper;
pub use window::{ResizeEdge, Window, WindowHitArea, MAX_WINDOWS};

use crate::drivers::video::{self, VIDEO};
use crate::kernel::app_runtime::AppId;
use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, Ordering};

pub static COMPOSITOR_RUNNING: AtomicBool = AtomicBool::new(false);

// Retain button transitions while coalescing high-rate motion between frames.
const POINTER_QUEUE_CAPACITY: usize = 32;
type PointerEvent = (i32, i32, u32);

/// Where the desktop information card is drawn, when enabled and the screen
/// is large enough for it.
fn desktop_card_region(width: usize, height: usize) -> Option<Rect> {
    if !crate::kernel::preferences::desktop_widgets_enabled() || width < 240 || height < 150 {
        return None;
    }
    Some(Rect::new(
        width.saturating_sub(crate::ui::card::CARD_W + 14) as i32,
        (desktop::BAR_HEIGHT + 12) as i32,
        crate::ui::card::CARD_W,
        crate::ui::card::CARD_H,
    ))
}

/// Grow a rectangle by `margin` on every side (used for shadow regions).
fn expand_rect(rect: Rect, margin: i32) -> Rect {
    if rect.w == 0 || rect.h == 0 {
        return rect;
    }
    let margin = margin.max(0) as usize;
    Rect::new(
        rect.x - margin as i32,
        rect.y - margin as i32,
        rect.w + margin * 2,
        rect.h + margin * 2,
    )
}

fn parse_pin_count(value: &[u8]) -> Option<usize> {
    match value {
        [digit] if digit.is_ascii_digit() => Some((digit - b'0') as usize),
        [tens, ones] if tens.is_ascii_digit() && ones.is_ascii_digit() => {
            Some(((tens - b'0') * 10 + (ones - b'0')) as usize)
        }
        _ => None,
    }
}

/// Writes `desktop.dock.<index>` into `buffer` and returns the used slice.
fn write_dock_pin_key(index: usize, buffer: &mut [u8; 16]) -> &[u8] {
    const PREFIX: &[u8] = b"desktop.dock.";
    buffer[..PREFIX.len()].copy_from_slice(PREFIX);
    let mut len = PREFIX.len();
    if index >= 10 {
        buffer[len] = b'0' + (index / 10) as u8;
        len += 1;
    }
    buffer[len] = b'0' + (index % 10) as u8;
    len += 1;
    &buffer[..len]
}

/// Persist the dock pins as one preference transaction.
fn save_dock_pins(pins: &[Option<AppId>]) -> Result<bool, &'static str> {
    let mut keys = [[0u8; 16]; desktop::MAX_DOCK_PINS];
    let mut key_lengths = [0usize; desktop::MAX_DOCK_PINS];
    for index in 0..pins.len().min(desktop::MAX_DOCK_PINS) {
        key_lengths[index] = write_dock_pin_key(index, &mut keys[index]).len();
    }
    let written = pins.iter().flatten().count();
    let count_value = [b'0' + written as u8];
    let mut entries: [(&[u8], &[u8]); desktop::MAX_DOCK_PINS + 1] =
        [(&[], &[]); desktop::MAX_DOCK_PINS + 1];
    entries[0] = (b"desktop.dock.count", &count_value);
    let mut len = 1;
    let mut slot = 0usize;
    for pin in pins.iter().flatten() {
        entries[len] = (&keys[slot][..key_lengths[slot]], pin.as_str().as_bytes());
        slot += 1;
        len += 1;
    }
    crate::kernel::preferences::set_batch(&entries[..len])
}

#[derive(Copy, Clone)]
struct ResizeGesture {
    id: usize,
    edge: ResizeEdge,
    x: i32,
    y: i32,
    wx: i32,
    wy: i32,
    ww: usize,
    wh: usize,
}

static POINTER_EVENTS: Spinlock<([PointerEvent; POINTER_QUEUE_CAPACITY], usize)> =
    Spinlock::new(([(0, 0, 0); POINTER_QUEUE_CAPACITY], 0));

pub struct CompositorEngine {
    pub running: bool,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub back_buffer: Surface,
    pub windows: [Option<Window>; MAX_WINDOWS],
    pub next_window_id: usize,
    pub cursor: Cursor,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub mouse_buttons: u8,
    pub last_mouse_buttons: u8,
    pub dragging_window_id: Option<usize>,
    drag_snap_preview: Option<Rect>,
    pub drag_offset_x: i32,
    pub drag_offset_y: i32,
    resize_gesture: Option<ResizeGesture>,
    pub focused_window_id: Option<usize>,
    pub highest_z: usize,
    pub frame_count: u64,
    animation_start: u64,
    rendered_tick: u64,
    client_frame_pending: bool,
    client_dirty_window: Option<usize>,
    client_dirty_multi: bool,
    scene_dirty: bool,
    preference_generation: u64,
    /// Accessibility flags seen by the last draw pass, so a change re-opens
    /// the Glassy frame gate and refreshes reduced-motion/high-contrast styling.
    last_accessibility: Option<(bool, bool)>,
    present_damage: Option<Rect>,
    last_cursor: (i32, i32, bool, bool),
    hovered_dock_icon: Option<usize>,
    panel: desktop::Panel,
    painted_panel: desktop::Panel,
    pending_power: Option<crate::kernel::power::Action>,
    pending_power_profile: Option<u8>,
    pending_launch: Option<crate::kernel::app_runtime::AppId>,
    pending_lock_enter: bool,
    dock: desktop::Dock,
    dock_lift: [u8; desktop::DOCK_CAPACITY],
    dock_bounce: [u8; desktop::DOCK_CAPACITY],
    /// Glassy Engine bridge: shared interaction/animation foundation.
    glassy: Option<glassy_bridge::GlassyDesktop>,
    /// User-configured dock pins, persisted as indexed preference keys.
    dock_pins: [Option<crate::kernel::app_runtime::AppId>; desktop::MAX_DOCK_PINS],
    dock_pin_count: usize,
    pending_dock_save: bool,
    panel_anim_step: u8,
    panel_closing: bool,
    last_titlebar_click: (usize, u64),
    pub(crate) alt_tab_until: u64,
    /// Set while the shell services input: renders requested by event
    /// handlers are coalesced into the one draw at the end of the service
    /// pass instead of re-rendering the whole scene per event.
    defer_render: bool,
    /// Overlay visibility in the previous frame, so the regions they vacated
    /// are still presented when they disappear.
    alt_tab_shown: bool,
    toast_shown: bool,
}

unsafe impl Send for CompositorEngine {}
unsafe impl Sync for CompositorEngine {}

impl CompositorEngine {
    pub const fn new() -> Self {
        Self {
            running: false,
            width: 0,
            height: 0,
            stride: 0,
            back_buffer: Surface::empty(),
            windows: [
                None, None, None, None, None, None, None, None, None, None, None, None, None, None,
                None, None,
            ],
            next_window_id: 1,
            cursor: Cursor::new(),
            mouse_x: 200,
            mouse_y: 150,
            mouse_buttons: 0,
            last_mouse_buttons: 0,
            dragging_window_id: None,
            drag_snap_preview: None,
            drag_offset_x: 0,
            drag_offset_y: 0,
            resize_gesture: None,
            focused_window_id: None,
            highest_z: 0,
            frame_count: 0,
            animation_start: 0,
            rendered_tick: 0,
            client_frame_pending: false,
            client_dirty_window: None,
            client_dirty_multi: false,
            scene_dirty: true,
            preference_generation: 0,
            last_accessibility: None,
            present_damage: None,
            last_cursor: (0, 0, false, false),
            hovered_dock_icon: None,
            panel: desktop::Panel::Closed,
            painted_panel: desktop::Panel::Closed,
            pending_power: None,
            pending_power_profile: None,
            pending_launch: None,
            pending_lock_enter: false,
            dock: desktop::Dock::EMPTY,
            dock_lift: [0; desktop::DOCK_CAPACITY],
            dock_bounce: [0; desktop::DOCK_CAPACITY],
            glassy: None,
            dock_pins: [None; desktop::MAX_DOCK_PINS],
            dock_pin_count: 0,
            pending_dock_save: false,
            panel_anim_step: 8,
            panel_closing: false,
            last_titlebar_click: (0, 0),
            alt_tab_until: 0,
            defer_render: false,
            alt_tab_shown: false,
            toast_shown: false,
        }
    }

    /// Initialize the compositor engine and display resolution
    pub fn init(&mut self) {
        // Prefer the larger of VirtIO-GPU's reported mode and OVMF's GOP mode:
        // e.g. `1918x1003` beats GOP's `1280x800`, while GOP's `1280x800` beats
        // GTK's initial `640x480` window placeholder.
        let virtio_display = crate::drivers::virtio_gpu::dimensions()
            .filter(|&(w, h)| w >= 320 && h >= 200)
            .map(|(w, h)| (w as usize, h as usize, w as usize));
        let gop_display = {
            let v = VIDEO.lock();
            if v.available && v.width > 0 && v.height > 0 {
                Some((v.width, v.height, v.pitch))
            } else {
                None
            }
        };
        let display = match (virtio_display, gop_display) {
            (Some(vt), Some(gop)) => {
                if vt.0 * vt.1 >= gop.0 * gop.1 {
                    Some(vt)
                } else {
                    Some(gop)
                }
            }
            (Some(vt), None) => Some(vt),
            (None, Some(gop)) => Some(gop),
            (None, None) => None,
        };

        let Some((w, h, pitch)) = display else {
            self.width = 0;
            self.height = 0;
            self.stride = 0;
            crate::drivers::serial::println(
                "Compositor: No active framebuffer dimensions; initialization deferred",
            );
            return;
        };

        self.width = w;
        self.height = h;
        self.stride = pitch;

        // Allocate offscreen back-buffer surface
        if let Some(surface) = Surface::new(w, h) {
            self.back_buffer = surface;
            crate::drivers::serial::print("Compositor: Allocated offscreen back-buffer: ");
            crate::drivers::serial::print_u64(w as u64);
            crate::drivers::serial::print("x");
            crate::drivers::serial::print_u64(h as u64);
            crate::drivers::serial::println(" ARGB8888");
        } else {
            crate::drivers::serial::println("Compositor: Failed to allocate offscreen back buffer");
        }

        self.cursor.x = (w / 2) as i32;
        self.cursor.y = (h / 2) as i32;
        self.mouse_x = self.cursor.x;
        self.mouse_y = self.cursor.y;
        crate::drivers::mouse::set_position(self.mouse_x, self.mouse_y);

        crate::drivers::serial::println(
            "Compositor: Aegis64 Window Server & Framebuffer Engine Initialized",
        );
        // Glassy Engine is initialized against the honest software
        // compositor capabilities: no shader, distortion or dynamic lighting
        // support is claimed until a GPU backend reports it.
        self.glassy = Some(glassy_bridge::GlassyDesktop::new());
    }

    pub(crate) fn mark_client_dirty(&mut self, win_id: usize) {
        self.client_frame_pending = true;
        match self.client_dirty_window {
            None => self.client_dirty_window = Some(win_id),
            Some(prev) if prev == win_id => {}
            Some(_) => self.client_dirty_multi = true,
        }
    }

    /// Start the compositor and present the initial desktop scene.
    pub fn start(&mut self) {
        if self.running {
            return;
        }

        if self.width == 0 || self.height == 0 {
            crate::drivers::serial::println(
                "Compositor: Cannot start without an active display mode",
            );
            return;
        }

        if !self.back_buffer.is_valid() {
            if let Some(surface) = Surface::new(self.width, self.height) {
                self.back_buffer = surface;
            }
        }

        if !self.back_buffer.is_valid() {
            crate::drivers::serial::println("Compositor: Cannot start without a back buffer");
            return;
        }

        POINTER_EVENTS.lock().1 = 0;
        self.last_mouse_buttons = 0;
        self.panel = desktop::Panel::Closed;
        self.painted_panel = desktop::Panel::Closed;
        self.pending_power = None;
        self.pending_launch = None;
        self.dock_lift.fill(0);
        self.animation_start = crate::drivers::pit::get_ticks();
        self.load_dock_pins();
        self.scene_dirty = true;
        self.running = true;
        COMPOSITOR_RUNNING.store(true, Ordering::SeqCst);
        self.render_frame();
        crate::drivers::serial::println(
            "Compositor: Native framebuffer compositor active (Purple Desktop UI online)",
        );
    }

    /// Allocate the replacement surface before changing the display mode.
    fn set_video_mode(&mut self, width: usize, height: usize) -> Result<(), &'static str> {
        if width < 640 || height < 480 {
            return Err("Invalid compositor dimensions");
        }
        let Some(mut new_back) = Surface::new(width, height) else {
            return Err("Could not allocate compositor back buffer");
        };
        if !crate::drivers::gpu::GPU
            .lock()
            .set_vbe_mode(width as u16, height as u16, 32)
        {
            new_back.destroy();
            return Err("Bochs VBE unavailable");
        }
        {
            let mut video = VIDEO.lock();
            video.width = width;
            video.height = height;
            video.pitch = width;
            video.bpp = 32;
        }
        if self.back_buffer.is_valid() {
            self.back_buffer.destroy();
        }
        self.back_buffer = new_back;
        self.width = width;
        self.height = height;
        self.stride = width;
        self.cursor.x = self.cursor.x.clamp(0, (width as i32).saturating_sub(1));
        self.cursor.y = self.cursor.y.clamp(0, (height as i32).saturating_sub(1));
        self.mouse_x = self.cursor.x;
        self.mouse_y = self.cursor.y;
        crate::drivers::mouse::set_position(self.mouse_x, self.mouse_y);

        let (ax, ay, aw, ah) = self.work_area();
        for win in self.windows.iter_mut().flatten() {
            if win.is_maximized
                && aw > window::MIN_CLIENT_WIDTH + 2
                && ah > win.titlebar_height() + 2 + window::MIN_CLIENT_HEIGHT
            {
                let cw = aw - 2;
                let ch = ah - win.titlebar_height() - 2;
                if win.resize_surface(cw, ch) {
                    win.x = ax;
                    win.y = ay;
                    win.client_event([client::EVENT_RESIZE, cw as u32, ch as u32, 0]);
                }
            } else {
                let max_x = (ax + aw as i32 - win.total_w() as i32).max(ax);
                let max_y = (ay + ah as i32 - win.total_h() as i32).max(ay);
                win.x = win.x.clamp(ax, max_x);
                win.y = win.y.clamp(ay, max_y);
            }
        }
        self.scene_dirty = true;
        self.present_damage = None;
        if self.running {
            self.render_frame();
        }
        Ok(())
    }

    /// Stop compositor and return to text console
    pub fn stop(&mut self) {
        if !self.running {
            return;
        }
        self.running = false;
        COMPOSITOR_RUNNING.store(false, Ordering::SeqCst);
        POINTER_EVENTS.lock().1 = 0;
        self.dragging_window_id = None;
        self.resize_gesture = None;

        // Restore text mode top bar on console
        if video::is_available() {
            video::clear_screen(video::COLOR_PURPLE_BG);
            video::redraw_top_bar("Purple OS / Aegis64 Native Console [Pure Rust x86-64]");
        }

        crate::drivers::serial::println("Compositor: Stopped, returned to native text console");
    }

    /// Count number of active open windows
    pub fn window_count(&self) -> usize {
        self.windows.iter().filter(|w| w.is_some()).count()
    }

    /// Create a new window and bring it to front
    pub fn create_window(
        &mut self,
        title: &str,
        x: i32,
        y: i32,
        width: usize,
        height: usize,
    ) -> Option<usize> {
        self.create_window_with_mode(title, x, y, width, height, false)
    }

    pub(crate) fn create_window_with_mode(
        &mut self,
        title: &str,
        x: i32,
        y: i32,
        width: usize,
        height: usize,
        is_csd: bool,
    ) -> Option<usize> {
        let slot = self.windows.iter().position(|w| w.is_none())?;
        let id = self.next_window_id;
        self.next_window_id = id
            .checked_add(1)
            .filter(|next| *next <= i64::MAX as usize)?;

        let titlebar = if is_csd { 0 } else { window::TITLEBAR_HEIGHT };
        let (ax, ay, aw, ah) = self.work_area();
        if width < window::MIN_CLIENT_WIDTH
            || height < window::MIN_CLIENT_HEIGHT
            || width.saturating_add(2) > aw
            || height.saturating_add(titlebar + 2) > ah
        {
            return None;
        }
        let max_x = (ax + aw as i32 - width as i32 - 2).max(ax);
        let max_y = (ay + ah as i32 - height as i32 - titlebar as i32 - 2).max(ay);
        let mut win = Window::new(
            id,
            title,
            x.clamp(ax, max_x),
            y.clamp(ay, max_y),
            width,
            height,
        )?;
        win.is_csd = is_csd;
        self.bump_z();
        self.highest_z = self.highest_z.saturating_add(1);
        win.z_order = self.highest_z;
        win.is_focused = true;

        // Unfocus previous windows
        for other in self.windows.iter_mut().flatten() {
            if other.is_focused {
                other.client_event([client::EVENT_FOCUS, 0, 0, 0]);
            }
            other.is_focused = false;
        }

        self.windows[slot] = Some(win);
        self.focused_window_id = Some(id);

        if self.running {
            self.render_frame();
        }

        Some(id)
    }

    /// Close and destroy a window by ID
    pub fn close_window(&mut self, id: usize) -> bool {
        crate::ui::bar::clear_window_menus(id);
        let mut closed = false;
        for slot in self.windows.iter_mut() {
            if let Some(win) = slot {
                if win.id == id {
                    win.destroy();
                    *slot = None;
                    closed = true;
                    break;
                }
            }
        }

        if closed {
            if self.focused_window_id == Some(id) {
                self.focus_highest_window();
            }
            if self.dragging_window_id == Some(id) {
                self.dragging_window_id = None;
                if let Some(glassy) = self.glassy.as_mut() {
                    glassy.window_drag_end(id);
                }
            }
            if self.resize_gesture.is_some_and(|g| g.id == id) {
                self.resize_gesture = None;
            }
            if self.client_dirty_window == Some(id) {
                self.client_dirty_window = None;
            }
            self.scene_dirty = true;
            if self.running {
                self.render_frame();
            }
        }

        closed
    }

    /// Focus a window by ID and bring it to the top of the Z-stack
    pub fn focus_window(&mut self, id: usize) -> bool {
        self.focus_window_inner(id, true)
    }

    /// `render` is false when the caller is already inside a draw pass or a
    /// service pass that will present once at the end.
    fn focus_window_inner(&mut self, id: usize, render: bool) -> bool {
        if !self
            .windows
            .iter()
            .flatten()
            .any(|w| w.id == id && w.is_visible)
        {
            return false;
        }
        self.bump_z();
        self.highest_z = self.highest_z.saturating_add(1);
        let new_z = self.highest_z;
        let restore_y = self.height as i32 - 90;
        for win in self.windows.iter_mut().flatten() {
            let was_focused = win.is_focused;
            win.is_focused = win.id == id;
            if win.id == id {
                win.z_order = new_z;
                win.focus_pulse = 6;
                if win.is_minimized {
                    win.minimizing = false;
                    win.is_minimized = false;
                    win.trigger_glide(win.x, restore_y);
                }
            }
            if was_focused != win.is_focused {
                win.client_event([client::EVENT_FOCUS, u32::from(win.is_focused), 0, 0]);
            }
        }
        self.focused_window_id = Some(id);
        if render {
            self.render_frame();
        }
        true
    }

    fn bump_z(&mut self) {
        if self.highest_z < usize::MAX - MAX_WINDOWS - 1 {
            return;
        }
        let mut order = [usize::MAX; MAX_WINDOWS];
        let mut n = 0;
        for (i, w) in self.windows.iter().enumerate() {
            if w.is_some() {
                order[n] = i;
                n += 1;
            }
        }
        for i in 1..n {
            let k = order[i];
            let z = self.windows[k].as_ref().map_or(0, |w| w.z_order);
            let mut j = i;
            while j > 0 && self.windows[order[j - 1]].as_ref().map_or(0, |w| w.z_order) > z {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = k;
        }
        for (z, slot) in order[..n].iter().enumerate() {
            if let Some(w) = self.windows[*slot].as_mut() {
                w.z_order = z + 1;
            }
        }
        self.highest_z = n;
    }

    fn work_area(&self) -> (i32, i32, usize, usize) {
        let left = 72usize.min(self.width / 4);
        let y = desktop::BAR_HEIGHT as i32;
        (
            left as i32,
            y,
            self.width.saturating_sub(left + 8),
            self.height.saturating_sub(y as usize + 10),
        )
    }

    fn dock_pin_index(&self, item: desktop::DockItem) -> Option<usize> {
        let id = item.app_id()?;
        self.dock_pins[..self.dock_pin_count]
            .iter()
            .position(|pin| pin.is_some_and(|pin| pin.as_str() == id))
    }

    fn pin_app(&mut self, id: AppId) -> bool {
        if self.dock_pin_count == desktop::MAX_DOCK_PINS
            || self.dock_pins[..self.dock_pin_count]
                .iter()
                .flatten()
                .any(|pin| pin.as_str() == id.as_str())
        {
            return false;
        }
        self.dock_pins[self.dock_pin_count] = Some(id);
        self.dock_pin_count += 1;
        self.pending_dock_save = true;
        true
    }

    fn unpin_app(&mut self, item: desktop::DockItem) -> bool {
        let Some(index) = self.dock_pin_index(item) else {
            return false;
        };
        for slot in index..self.dock_pin_count - 1 {
            self.dock_pins[slot] = self.dock_pins[slot + 1];
        }
        self.dock_pin_count -= 1;
        self.dock_pins[self.dock_pin_count] = None;
        self.pending_dock_save = true;
        true
    }

    /// Load dock pins from `desktop.dock.count` + `desktop.dock.N`.
    ///
    /// With no stored count the defaults seed the dock, together with the
    /// legacy comma-separated `desktop.dock` list. An explicit count of zero
    /// is a real state: every pin was removed, so the defaults must not come
    /// back on the next boot.
    fn load_dock_pins(&mut self) {
        use crate::kernel::app_runtime::launcher_for_id;
        let mut value = [0u8; 64];
        let stored = match crate::kernel::preferences::get(b"desktop.dock.count", &mut value) {
            Ok(Some(length)) => parse_pin_count(&value[..length]),
            _ => None,
        };
        let mut pins: [Option<AppId>; desktop::MAX_DOCK_PINS] =
            [None; desktop::MAX_DOCK_PINS];
        let mut count = 0usize;
        match stored {
            Some(total) => {
                for index in 0..total.min(desktop::MAX_DOCK_PINS) {
                    let mut key = [0u8; 16];
                    let key = write_dock_pin_key(index, &mut key);
                    let mut raw = [0u8; 64];
                    let Ok(Some(length)) = crate::kernel::preferences::get(key, &mut raw) else {
                        continue;
                    };
                    let Ok(id) = core::str::from_utf8(&raw[..length]) else {
                        continue;
                    };
                    let Some(app) = launcher_for_id(id) else {
                        continue;
                    };
                    if pins[..count]
                        .iter()
                        .flatten()
                        .any(|pin| pin.as_str() == app.as_str())
                    {
                        continue;
                    }
                    pins[count] = Some(app);
                    count += 1;
                }
            }
            None => {
                for id in desktop::DEFAULT_DOCK_PINS {
                    let Some(app) = launcher_for_id(id) else {
                        continue;
                    };
                    pins[count] = Some(app);
                    count += 1;
                }
                let mut legacy = [0u8; 64];
                if let Ok(Some(length)) =
                    crate::kernel::preferences::get(b"desktop.dock", &mut legacy)
                {
                    if let Ok(saved) = core::str::from_utf8(&legacy[..length]) {
                        for id in saved.split(',').filter(|id| !id.is_empty()) {
                            if count == desktop::MAX_DOCK_PINS {
                                break;
                            }
                            let Some(app) = launcher_for_id(id) else {
                                continue;
                            };
                            if pins[..count]
                                .iter()
                                .flatten()
                                .any(|pin| pin.as_str() == app.as_str())
                            {
                                continue;
                            }
                            pins[count] = Some(app);
                            count += 1;
                        }
                    }
                }
            }
        }
        self.dock_pins = pins;
        self.dock_pin_count = count;
    }

    fn toggle_maximize(&mut self, id: usize) {
        let (ax, ay, aw, ah) = self.work_area();
        if let Some(w) = self.get_window_mut(id) {
            let titlebar = w.titlebar_height();
            if w.is_maximized || w.snap_state != 0 {
                let (old_x, old_y) = (w.x, w.y);
                let (x, y, cw, ch) = (w.prev_x, w.prev_y, w.prev_w, w.prev_h);
                if w.resize_surface(cw, ch) {
                    w.x = x;
                    w.y = y;
                    w.is_maximized = false;
                    w.snap_state = 0;
                    w.trigger_glide(old_x, old_y);
                    w.client_event([client::EVENT_RESIZE, cw as u32, ch as u32, 0]);
                }
            } else if aw > window::MIN_CLIENT_WIDTH + 2
                && ah > window::MIN_CLIENT_HEIGHT + titlebar + 2
            {
                let (old_x, old_y) = (w.x, w.y);
                w.prev_x = w.x;
                w.prev_y = w.y;
                w.prev_w = w.client_w;
                w.prev_h = w.client_h;
                let (cw, ch) = (aw - 2, ah - titlebar - 2);
                if w.resize_surface(cw, ch) {
                    w.x = ax;
                    w.y = ay;
                    w.is_maximized = true;
                    w.snap_state = 1;
                    w.trigger_glide(old_x, old_y);
                    w.client_event([client::EVENT_RESIZE, cw as u32, ch as u32, 0]);
                }
            }
        }
        self.render_frame();
    }

    fn compute_snap_zone(&self, x: i32, y: i32) -> Option<(u8, Rect)> {
        let (ax, ay, aw, ah) = self.work_area();
        let edge = 18;
        let left = x <= ax + edge;
        let right = x >= ax + aw as i32 - edge;
        let top = y <= ay + edge;
        let bottom = y >= ay + ah as i32 - edge;
        if !left && !right && !top && !bottom {
            return None;
        }
        let state = if top && !left && !right {
            1
        } else if left && top {
            2
        } else if right && top {
            3
        } else if left && bottom {
            4
        } else if right && bottom {
            5
        } else if left {
            6
        } else if right {
            7
        } else {
            return None;
        };
        let (cols, rows, col, row) = match state {
            1 => (1, 1, 0, 0),
            2 => (2, 2, 0, 0),
            3 => (2, 2, 1, 0),
            4 => (2, 2, 0, 1),
            5 => (2, 2, 1, 1),
            6 => (2, 1, 0, 0),
            _ => (2, 1, 1, 0),
        };
        let cell_w = aw / cols;
        let cell_h = ah / rows;
        Some((
            state,
            Rect::new(ax + (col * cell_w) as i32, ay + (row * cell_h) as i32, cell_w, cell_h),
        ))
    }

    pub fn tile_all_windows(&mut self) -> usize {
        let (ax, ay, aw, ah) = self.work_area();
        let mut ids = [0usize; MAX_WINDOWS];
        let mut count = 0usize;
        for w in self.windows.iter().flatten() {
            if w.is_visible && !w.is_minimized {
                ids[count] = w.id;
                count += 1;
            }
        }
        if count == 0 {
            return 0;
        }
        let cols = if count <= 2 { count } else if count <= 4 { 2 } else { 3 };
        let rows = (count + cols - 1) / cols;
        let gap: usize = 8;
        let cell_w = aw.saturating_sub(gap * (cols + 1)) / cols;
        let cell_h = ah.saturating_sub(gap * (rows + 1)) / rows;
        for (idx, &id) in ids[..count].iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            if let Some(w) = self.get_window_mut(id) {
                let titlebar = w.titlebar_height();
                let cw = cell_w.saturating_sub(2);
                let ch = cell_h.saturating_sub(titlebar + 2);
                if cw >= window::MIN_CLIENT_WIDTH && ch >= window::MIN_CLIENT_HEIGHT {
                    if w.snap_state == 0 && !w.is_maximized {
                        w.prev_x = w.x;
                        w.prev_y = w.y;
                        w.prev_w = w.client_w;
                        w.prev_h = w.client_h;
                    }
                    if w.resize_surface(cw, ch) {
                        let (old_x, old_y) = (w.x, w.y);
                        w.x = ax + (gap + col * (cell_w + gap)) as i32;
                        w.y = ay + (gap + row * (cell_h + gap)) as i32;
                        w.is_maximized = false;
                        w.snap_state = 8;
                        w.trigger_glide(old_x, old_y);
                        w.client_event([client::EVENT_RESIZE, cw as u32, ch as u32, 0]);
                    }
                }
            }
        }
        self.scene_dirty = true;
        self.render_frame();
        count
    }

    pub fn cascade_windows(&mut self) -> usize {
        let (ax, ay, aw, ah) = self.work_area();
        let mut ids = [0usize; MAX_WINDOWS];
        let mut count = 0usize;
        for w in self.windows.iter().flatten() {
            if w.is_visible && !w.is_minimized {
                ids[count] = w.id;
                count += 1;
            }
        }
        if count == 0 {
            return 0;
        }
        let step: i32 = 28;
        let base_w = (aw * 2 / 3).max(window::MIN_CLIENT_WIDTH + 64).min(aw.saturating_sub(48));
        let base_h = (ah * 2 / 3).max(window::MIN_CLIENT_HEIGHT + 64).min(ah.saturating_sub(48));
        for (idx, &id) in ids[..count].iter().enumerate() {
            if let Some(w) = self.get_window_mut(id) {
                let titlebar = w.titlebar_height();
                let cw = base_w.saturating_sub(2);
                let ch = base_h.saturating_sub(titlebar + 2);
                if cw >= window::MIN_CLIENT_WIDTH && ch >= window::MIN_CLIENT_HEIGHT && w.resize_surface(cw, ch) {
                    let (old_x, old_y) = (w.x, w.y);
                    let off = (idx as i32 % 8) * step;
                    w.x = ax + 16 + off;
                    w.y = ay + 12 + off;
                    w.is_maximized = false;
                    w.snap_state = 0;
                    w.trigger_glide(old_x, old_y);
                    w.client_event([client::EVENT_RESIZE, cw as u32, ch as u32, 0]);
                }
            }
        }
        self.scene_dirty = true;
        self.render_frame();
        count
    }

    pub fn toggle_show_desktop(&mut self) -> bool {
        let any_open = self.windows.iter().flatten().any(|w| w.is_visible && !w.is_minimized);
        if any_open {
            for w in self.windows.iter_mut().flatten() {
                if w.is_visible && !w.is_minimized {
                    w.is_minimized = true;
                    w.is_focused = false;
                    w.minimizing = false;
                }
            }
            self.focused_window_id = None;
        } else {
            let mut last_id = None;
            let restore_y = (self.height as i32 - 80).max(0);
            for w in self.windows.iter_mut().flatten() {
                if w.is_visible && w.is_minimized {
                    w.is_minimized = false;
                    w.minimizing = false;
                    w.trigger_glide(w.x, restore_y);
                    last_id = Some(w.id);
                }
            }
            if let Some(id) = last_id {
                self.focus_window(id);
            }
        }
        self.scene_dirty = true;
        self.render_frame();
        any_open
    }

    pub fn snap_focused_half(&mut self, left: bool) -> bool {
        let Some(id) = self.focused_window_id else {
            return false;
        };
        let (ax, ay, aw, ah) = self.work_area();
        let target_x = if left { ax + 4 } else { ax + aw as i32 - 4 };
        let target_y = ay + (ah / 2) as i32;
        self.snap_window_at(id, target_x, target_y);
        true
    }

    pub fn toggle_maximize_focused(&mut self) -> bool {
        let Some(id) = self.focused_window_id else {
            return false;
        };
        self.toggle_maximize(id);
        true
    }

    fn snap_window_at(&mut self, id: usize, x: i32, y: i32) {
        let (ax, ay, aw, ah) = self.work_area();
        let edge = 18;
        let left = x <= ax + edge;
        let right = x >= ax + aw as i32 - edge;
        let top = y <= ay + edge;
        let bottom = y >= ay + ah as i32 - edge;
        if !left && !right && !top && !bottom {
            return;
        }
        let state = if top && !left && !right {
            1
        } else if left && top {
            2
        } else if right && top {
            3
        } else if left && bottom {
            4
        } else if right && bottom {
            5
        } else if left {
            6
        } else if right {
            7
        } else {
            return;
        };
        if let Some(w) = self.get_window_mut(id) {
            if w.snap_state == 0 && !w.is_maximized {
                w.prev_x = w.x;
                w.prev_y = w.y;
                w.prev_w = w.client_w;
                w.prev_h = w.client_h;
            }
            let titlebar = w.titlebar_height();
            let (cols, rows, col, row) = match state {
                1 => (1, 1, 0, 0),
                2 => (2, 2, 0, 0),
                3 => (2, 2, 1, 0),
                4 => (2, 2, 0, 1),
                5 => (2, 2, 1, 1),
                6 => (2, 1, 0, 0),
                _ => (2, 1, 1, 0),
            };
            let cell_w = aw / cols;
            let cell_h = ah / rows;
            let cw = cell_w.saturating_sub(2);
            let ch = cell_h.saturating_sub(titlebar + 2);
            if cw >= window::MIN_CLIENT_WIDTH
                && ch >= window::MIN_CLIENT_HEIGHT
                && w.resize_surface(cw, ch)
            {
                let (old_x, old_y) = (w.x, w.y);
                let tx = ax + (col * cell_w) as i32;
                let ty = ay + (row * cell_h) as i32;
                w.is_maximized = state == 1;
                w.snap_state = state;
                w.trigger_glide(old_x, old_y);
                crate::glassy::subengines::snap_fluid::begin_snap(
                    id, old_x, old_y, w.prev_w.max(320), w.prev_h.max(240), tx, ty, cw, ch, state,
                );
                w.client_event([client::EVENT_RESIZE, cw as u32, ch as u32, 0]);
            }
        }
        self.render_frame();
    }

    pub fn cycle_window_focus(&mut self, reverse: bool) -> bool {
        let mut order = [usize::MAX; MAX_WINDOWS];
        let mut n = 0;
        for (i, w) in self.windows.iter().enumerate() {
            if let Some(w) = w {
                if w.is_visible {
                    order[n] = i;
                    n += 1;
                }
            }
        }
        if n == 0 {
            return false;
        }
        for i in 1..n {
            let k = order[i];
            let z = self.windows[k].as_ref().unwrap().z_order;
            let mut j = i;
            while j > 0 && self.windows[order[j - 1]].as_ref().unwrap().z_order > z {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = k;
        }
        let cur = self.focused_window_id.and_then(|id| {
            order[..n]
                .iter()
                .position(|i| self.windows[*i].as_ref().unwrap().id == id)
        });
        let pos = match (cur, reverse) {
            (Some(0), true) => n - 1,
            (Some(p), true) => p - 1,
            (Some(p), false) => (p + 1) % n,
            (None, _) => n - 1,
        };
        let id = self.windows[order[pos]].as_ref().unwrap().id;
        self.focus_window(id)
    }

    /// Focus the remaining window with the highest Z-order
    fn focus_highest_window(&mut self) {
        let mut max_z = 0;
        let mut top_id = None;

        for win in self.windows.iter().flatten() {
            if win.is_visible && !win.is_minimized && win.z_order >= max_z {
                max_z = win.z_order;
                top_id = Some(win.id);
            }
        }

        if let Some(id) = top_id {
            self.focus_window_inner(id, false);
        } else {
            if let Some(id) = self.focused_window_id {
                if let Some(w) = self.get_window_mut(id) {
                    if w.is_focused {
                        w.is_focused = false;
                        w.client_event([client::EVENT_FOCUS, 0, 0, 0]);
                    }
                }
            }
            self.focused_window_id = None;
        }
    }

    /// Move a window to new coordinates
    pub fn move_window(&mut self, id: usize, new_x: i32, new_y: i32) -> bool {
        let (ax, ay, aw, ah) = self.work_area();
        for win in self.windows.iter_mut().flatten() {
            if win.id == id {
                win.x = new_x.clamp(ax, (ax + aw as i32 - win.total_w() as i32).max(ax));
                win.y = new_y.clamp(ay, (ay + ah as i32 - win.total_h() as i32).max(ay));
                if self.running {
                    self.render_frame();
                }
                return true;
            }
        }
        false
    }

    /// Process mouse coordinates, button flags, and optional scroll wheel delta (`detail >> 8`).
    pub fn handle_mouse_event(&mut self, x: i32, y: i32, detail: u32) {
        let buttons = (detail & 0xFF) as u8;
        self.mouse_x = x;
        self.mouse_y = y;
        self.cursor.x = x;
        self.cursor.y = y;
        if crate::kernel::desktop_lock::is_locked() {
            let left_clicked = (buttons & 0x01) != 0 && (self.last_mouse_buttons & 0x01) == 0;
            self.last_mouse_buttons = buttons;
            let mode = crate::kernel::desktop_lock::ui_snapshot().mode;
            if mode == crate::kernel::desktop_lock::AuthMode::ChooseType {
                let on_r = lock_screen::glassy_on_button_rect(self.width, self.height);
                let off_r = lock_screen::glassy_off_button_rect(self.width, self.height);
                if left_clicked && on_r.contains(x, y) {
                    let _ = crate::kernel::desktop_lock::choose_secret_kind(
                        crate::kernel::desktop_lock::SecretKind::Pin,
                    );
                    self.mark_scene_dirty();
                } else if left_clicked && off_r.contains(x, y) {
                    let _ = crate::kernel::desktop_lock::choose_secret_kind(
                        crate::kernel::desktop_lock::SecretKind::Password,
                    );
                    self.mark_scene_dirty();
                } else if on_r.contains(x, y) || off_r.contains(x, y) {
                    self.mark_scene_dirty();
                }
                return;
            }
            if mode == crate::kernel::desktop_lock::AuthMode::GlassySetup {
                let on_r = lock_screen::glassy_on_button_rect(self.width, self.height);
                let off_r = lock_screen::glassy_off_button_rect(self.width, self.height);
                if left_clicked && on_r.contains(x, y) {
                    let _ = crate::kernel::desktop_lock::choose_glassy(true);
                    self.mark_scene_dirty();
                } else if left_clicked && off_r.contains(x, y) {
                    let _ = crate::kernel::desktop_lock::choose_glassy(false);
                    self.mark_scene_dirty();
                } else if on_r.contains(x, y) || off_r.contains(x, y) {
                    self.mark_scene_dirty();
                }
                return;
            }
            if left_clicked
                && lock_screen::unlock_button_rect(self.width, self.height).contains(x, y)
            {
                self.pending_lock_enter = true;
                self.mark_scene_dirty();
            } else if lock_screen::unlock_button_rect(self.width, self.height).contains(x, y) {
                self.mark_scene_dirty();
            }
            return;
        }

        let left_clicked = (buttons & 0x01) != 0 && (self.last_mouse_buttons & 0x01) == 0;
        let left_released = (buttons & 0x01) == 0 && (self.last_mouse_buttons & 0x01) != 0;
        let right_clicked = (buttons & 0x02) != 0 && (self.last_mouse_buttons & 0x02) == 0;
        self.last_mouse_buttons = buttons;

        if left_clicked
            && desktop::handle_voidgate_prompt_click(x, y, self.width, self.height)
        {
            self.mark_scene_dirty();
            return;
        }

        if left_released {
            if let Some(id) = self.dragging_window_id.take() {
                self.drag_snap_preview = None;
                if let Some(glassy) = self.glassy.as_mut() {
                    glassy.window_drag_end(id);
                }
                self.snap_window_at(id, x, y);
                self.resize_gesture = None;
                return;
            }
            if self.resize_gesture.take().is_some() {
                return;
            }
        }

        if self.panel == desktop::Panel::Closed
            && self.dragging_window_id.is_none()
            && self.resize_gesture.is_none()
        {
            if let Some(id) = self.focused_window_id {
                let holding_client = (buttons & 0x01) != 0 && !left_clicked;
                if self.windows.iter().flatten().any(|win| {
                    win.id == id
                        && win.owner.is_some()
                        && (!left_clicked
                            && (win.animated_client_rect().contains(x, y)
                                || left_released
                                || holding_client))
                }) {
                    self.client_pointer(id, x, y, detail);
                }
            }
        }

        if (buttons & 0x01) == 0 {
            self.dragging_window_id = None;
            self.resize_gesture = None;
        }

        if right_clicked {
            // Launcher rows: right click pins the app to the dock.
            if let desktop::Panel::Applications(launcher) = self.panel {
                let area = desktop::panel_region(self.width, self.height, self.panel);
                if area.contains(x, y) {
                    let action = desktop::panel_action(
                        desktop::Panel::Applications(launcher),
                        area,
                        x,
                        y,
                        &self.windows,
                        true,
                    );
                    if let DesktopAction::PinApp(id) = action {
                        self.pin_app(id);
                        self.scene_dirty = true;
                    }
                    return;
                }
            }
            // Dock icons: open the context menu for pinned entries.
            if let DesktopAction::DockIconClick(item) =
                desktop::hit_test(x, y, self.width, self.height, &self.dock, &self.dock_lift)
            {
                if self.dock_pin_index(item).is_some() {
                    if let Some(anchor) = desktop::dock_item_rect(
                        self.width,
                        self.height,
                        &self.dock,
                        &self.dock_lift,
                        item,
                    ) {
                        let closing = matches!(self.panel, desktop::Panel::DockMenu(open, _) if open == item);
                        if closing {
                            desktop::release_dock_compress();
                            self.panel = desktop::Panel::Closed;
                        } else {
                            if let Some(pos) = self.dock.items[..self.dock.len].iter().position(|&d| d == item) {
                                desktop::trigger_dock_right_click_compress(pos);
                            }
                            self.panel = desktop::Panel::DockMenu(item, anchor);
                        };
                        self.scene_dirty = true;
                        return;
                    }
                }
            }
            if self.panel != desktop::Panel::Closed {
                self.panel = desktop::Panel::Closed;
                self.scene_dirty = true;
            }
            return;
        }

        if let Some(g) = self.resize_gesture {
            if (buttons & 0x01) == 0 || !self.windows.iter().flatten().any(|w| w.id == g.id) {
                self.resize_gesture = None;
            } else {
                let dx = x - g.x;
                let dy = y - g.y;
                let (mut nx, mut ny, mut nw, mut nh) = (g.wx, g.wy, g.ww as i32, g.wh as i32);
                match g.edge {
                    ResizeEdge::North | ResizeEdge::NorthWest | ResizeEdge::NorthEast => {
                        ny += dy;
                        nh -= dy
                    }
                    _ => {}
                }
                match g.edge {
                    ResizeEdge::South | ResizeEdge::SouthWest | ResizeEdge::SouthEast => nh += dy,
                    _ => {}
                }
                match g.edge {
                    ResizeEdge::West | ResizeEdge::NorthWest | ResizeEdge::SouthWest => {
                        nx += dx;
                        nw -= dx
                    }
                    _ => {}
                }
                match g.edge {
                    ResizeEdge::East | ResizeEdge::NorthEast | ResizeEdge::SouthEast => nw += dx,
                    _ => {}
                }
                let (minw, minh) = (
                    window::MIN_CLIENT_WIDTH as i32,
                    window::MIN_CLIENT_HEIGHT as i32,
                );
                let titlebar = self
                    .windows
                    .iter()
                    .flatten()
                    .find(|w| w.id == g.id)
                    .map_or(window::TITLEBAR_HEIGHT, Window::titlebar_height);
                let maxw = (self.width as i32).max(minw);
                let maxh =
                    (self.height as i32 - desktop::BAR_HEIGHT as i32 - titlebar as i32).max(minh);
                if nw < minw {
                    if nx != g.wx {
                        nx = g.wx + g.ww as i32 - minw
                    }
                    nw = minw
                } else if nw > maxw {
                    nw = maxw;
                }
                if nh < minh {
                    if ny != g.wy {
                        ny = g.wy + g.wh as i32 - minh
                    }
                    nh = minh
                } else if nh > maxh {
                    nh = maxh;
                }
                nx = nx.clamp(0, (self.width as i32 - nw - 2).max(0));
                ny = ny.clamp(
                    desktop::BAR_HEIGHT as i32,
                    (self.height as i32 - nh - titlebar as i32 - 2).max(desktop::BAR_HEIGHT as i32),
                );
                if let Some(w) = self.get_window_mut(g.id) {
                    if w.resize_surface(nw as usize, nh as usize) {
                        w.x = nx;
                        w.y = ny;
                        w.is_maximized = false;
                        if w.owner.is_some() {
                            w.client_event([client::EVENT_RESIZE, nw as u32, nh as u32, 0]);
                        }
                    }
                }
                self.render_frame();
                return;
            }
        }

        // Handle window dragging in motion
        if let Some(drag_id) = self.dragging_window_id {
            if (buttons & 0x01) == 0 || !self.windows.iter().flatten().any(|w| w.id == drag_id) {
                self.dragging_window_id = None;
                if let Some(glassy) = self.glassy.as_mut() {
                    glassy.window_drag_end(drag_id);
                }
            } else {
                let mut new_x = x - self.drag_offset_x;
                let mut new_y = y - self.drag_offset_y;
                if crate::kernel::preferences::glassy_enabled() {
                    if let Some(glassy) = self.glassy.as_mut() {
                        let now_ms =
                            crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks());
                        if let Some((glassy_x, glassy_y)) =
                            glassy.window_drag_update(drag_id, (x, y), now_ms)
                        {
                            new_x = glassy_x;
                            new_y = glassy_y;
                        }
                    }
                }
                let (ax, ay, aw, ah) = self.work_area();
                let mut drag_damage: Option<Rect> = None;
                for win in self.windows.iter_mut().flatten() {
                    if win.id == drag_id {
                        let maxx = (ax + aw as i32 - win.total_w() as i32).max(ax);
                        let maxy = (ay + ah as i32 - win.total_h() as i32).max(ay);
                        let x = new_x.clamp(ax, maxx);
                        let y = new_y.clamp(ay, maxy);
                        if (win.x, win.y) != (x, y) {
                            let old_rect = win.damage_rect();
                            win.x = x;
                            win.y = y;
                            drag_damage = Some(old_rect.union(&win.damage_rect()));
                        }
                        break;
                    }
                }
                let new_preview = self.compute_snap_zone(x, y).map(|(_, r)| r);
                if new_preview != self.drag_snap_preview {
                    if let Some(old_r) = self.drag_snap_preview {
                        drag_damage = Some(match drag_damage {
                            Some(d) => d.union(&old_r),
                            None => old_r,
                        });
                    }
                    if let Some(new_r) = new_preview {
                        drag_damage = Some(match drag_damage {
                            Some(d) => d.union(&new_r),
                            None => new_r,
                        });
                    }
                    self.drag_snap_preview = new_preview;
                    self.scene_dirty = true;
                }
                if let Some(damage) = drag_damage {
                    self.present_damage = Some(match self.present_damage {
                        Some(pending) => pending.union(&damage),
                        None => damage,
                    });
                }
                return;
            }
        }

        // Handle left click hit-testing
        if left_clicked {
            use desktop::{DesktopAction, Panel};
            if self.panel == Panel::PowerBusy {
                return;
            }
            let panel_rect = desktop::panel_region(self.width, self.height, self.painted_panel);
            let panel_live = self.panel != Panel::Closed;
            let action = if panel_live && panel_rect.w != 0 && panel_rect.contains(x, y) {
                desktop::panel_action(
                    self.painted_panel,
                    panel_rect,
                    x,
                    y,
                    &self.windows,
                    false,
                )
            } else if panel_live && self.painted_panel.is_power() {
                DesktopAction::ShowPanel(Panel::QuickSettings)
            } else {
                desktop::hit_test(x, y, self.width, self.height, &self.dock, &self.dock_lift)
            };
            motion::trigger_liquid_press(x, y);
            let active_title_opt = self.focused_window_id.and_then(|fid| {
                self.windows.iter().flatten().find(|w| w.id == fid).map(|w| w.title_str())
            });
            match crate::ui::bar::handle_click(x, y, self.focused_window_id, active_title_opt, self.width) {
                crate::ui::bar::GlobalMenuClick::None => {}
                crate::ui::bar::GlobalMenuClick::Consumed => {
                    self.scene_dirty = true;
                    return;
                }
                crate::ui::bar::GlobalMenuClick::AppAction { window_id, action_id } => {
                    if let Some(win) = self.windows.iter_mut().flatten().find(|w| w.id == window_id) {
                        win.client_event([client::EVENT_MENU_ACTION, 0, 0, action_id]);
                    }
                    self.scene_dirty = true;
                    return;
                }
            }
            let next = match action {
                DesktopAction::PurpleLogoClick => {
                    crate::drivers::serial::println("Compositor: Purple logo clicked");
                    Some(if matches!(self.panel, Panel::Applications(_)) {
                        Panel::Closed
                    } else {
                        Panel::Applications(desktop::Launcher::NEW)
                    })
                }
                DesktopAction::TrayClick => Some(match self.panel {
                    Panel::QuickSettings | Panel::Detail(_) => Panel::Closed,
                    _ => Panel::QuickSettings,
                }),
                DesktopAction::DockTileWindows => {
                    let n = self.tile_all_windows();
                    if n > 0 {
                        let _ = crate::kernel::desktop_services::notify(
                            "Windows tiled",
                            "Grid layout applied from dock",
                            crate::kernel::desktop_services::NotificationLevel::Info,
                        );
                    }
                    Some(Panel::Closed)
                }
                DesktopAction::DockOverview => Some(if matches!(self.panel, Panel::Overview) {
                    Panel::Closed
                } else {
                    Panel::Overview
                }),
                DesktopAction::DockAppMenu => Some(if matches!(self.panel, Panel::Applications(_)) {
                    Panel::Closed
                } else {
                    Panel::Applications(desktop::Launcher::NEW)
                }),
                DesktopAction::DockIconClick(item) => {
                    if let Some(pos) = self.dock.items[..self.dock.len].iter().position(|&d| d == item) {
                        desktop::trigger_dock_left_click_pulse(pos);
                    }
                    let (first, multiple) = {
                        let mut windows = item.windows(&self.windows);
                        (
                            windows.next().map(|window| window.id),
                            windows.next().is_some(),
                        )
                    };
                    if multiple || item == desktop::DockItem::Overflow {
                        Some(
                            if matches!(self.panel, Panel::DockWindows(open, _) if open == item) {
                                Panel::Closed
                            } else {
                                Panel::DockWindows(item, 0)
                            },
                        )
                    } else if let Some(id) = first {
                        self.panel = Panel::Closed;
                        self.focus_window(id);
                        return;
                    } else if let Some(id) = item
                        .app_id()
                        .and_then(crate::kernel::app_runtime::launcher_for_id)
                    {
                        if let Some(pos) = self.dock.items[..self.dock.len]
                            .iter()
                            .position(|&d| d == item)
                        {
                            if crate::kernel::preferences::glassy_enabled() {
                                if let Some(glassy) = self.glassy.as_mut() {
                                    glassy.dock_launch(pos);
                                } else {
                                    self.dock_bounce[pos] = 14;
                                }
                            } else {
                                self.dock_bounce[pos] = 14;
                            }
                        }
                        self.pending_launch = Some(id);
                        Some(Panel::Closed)
                    } else {
                        Some(Panel::AppError("This application is not installed"))
                    }
                }
                DesktopAction::StopTask(id) => {
                    let focused_owner = self
                        .focused_window_id
                        .and_then(|focused| self.get_window_mut(focused))
                        .and_then(|window| window.owner);
                    if focused_owner == Some(id) {
                        let _ = crate::kernel::desktop_services::notify(
                            "Task manager",
                            "The active task cannot stop itself from this panel.",
                            crate::kernel::desktop_services::NotificationLevel::Warning,
                        );
                    } else {
                        match crate::kernel::task::kill_native(id) {
                            Ok(()) => {
                                let _ = crate::kernel::desktop_services::notify(
                                    "Application stopped",
                                    "The selected app will close.",
                                    crate::kernel::desktop_services::NotificationLevel::Success,
                                );
                            }
                            Err(error) => {
                                let _ = crate::kernel::desktop_services::notify(
                                    "Could not stop application",
                                    error,
                                    crate::kernel::desktop_services::NotificationLevel::Error,
                                );
                            }
                        }
                    }
                    self.panel = Panel::TaskManager;
                    self.scene_dirty = true;
                    return;
                }
                DesktopAction::FocusWindow(id) => {
                    self.panel = Panel::Closed;
                    self.focus_window(id);
                    return;
                }
                DesktopAction::ShowPanel(panel) => Some(panel),
                DesktopAction::LaunchApp(id) => {
                    self.pending_launch = Some(id);
                    Some(Panel::Closed)
                }
                DesktopAction::PinApp(id) => {
                    self.pin_app(id);
                    Some(self.panel)
                }
                DesktopAction::UnpinApp(item) => {
                    self.unpin_app(item);
                    Some(Panel::Closed)
                }
                DesktopAction::Power(action) => {
                    self.pending_power = Some(action);
                    Some(Panel::PowerBusy)
                }
                DesktopAction::SetPowerProfile(profile) => {
                    self.pending_power_profile = Some(profile);
                    Some(self.panel)
                }
                DesktopAction::None if self.panel != Panel::Closed => Some(Panel::Closed),
                DesktopAction::None => None,
            };
            if let Some(panel) = next {
                self.panel = panel;
                // Panel content can change without the panel identity changing
                // (volume meter, power profile); make sure it is repainted.
                self.scene_dirty = true;
                return;
            }

            // 2. Find window clicked under cursor, searching from highest Z to lowest Z
            let mut top_hit_idx = None;
            let mut highest_z = 0;

            for (i, win_opt) in self.windows.iter().enumerate() {
                if let Some(win) = win_opt {
                    if win.is_visible && !win.is_minimized && win.animated_total_rect().contains(x, y)
                    {
                        if win.z_order >= highest_z {
                            highest_z = win.z_order;
                            top_hit_idx = Some(i);
                        }
                    }
                }
            }

            if let Some(idx) = top_hit_idx {
                let (hit_area, win_id, win_x, win_y) = {
                    let win = self.windows[idx].as_ref().unwrap();
                    let rect = win.animated_total_rect();
                    (win.hit_test(x, y), win.id, rect.x, rect.y)
                };

                // Bring clicked window to front only if it is not already focused
                if self.focused_window_id != Some(win_id) {
                    self.focus_window(win_id);
                }

                match hit_area {
                    WindowHitArea::CloseButton => {
                        if let Some(glassy) = self.glassy.as_mut() {
                            glassy.window_drag_end(win_id);
                        }
                        self.dragging_window_id = None;
                        self.resize_gesture = None;
                        if let Some(owner_id) = self.get_window_mut(win_id).and_then(|w| w.owner) {
                            if crate::kernel::task::native_alive(owner_id) {
                                if let Some(win) = self.get_window_mut(win_id) {
                                    win.client_event([client::EVENT_CLOSE, 0, 0, 0]);
                                }
                            } else {
                                self.close_window(win_id);
                            }
                        } else {
                            self.close_window(win_id);
                        }
                    }
                    WindowHitArea::Client(_, _) => self.client_pointer(win_id, x, y, detail),
                    WindowHitArea::MaximizeButton => self.toggle_maximize(win_id),
                    WindowHitArea::MinimizeButton => {
                        for win in self.windows.iter_mut().flatten() {
                            if win.id == win_id {
                                win.minimizing = true;
                                win.anim_step = 0;
                                win.anim_dx = 0;
                                win.anim_dy = 280;
                                break;
                            }
                        }
                        self.scene_dirty = true;
                    }
                    WindowHitArea::Titlebar => {
                        let now = crate::drivers::pit::get_ticks();
                        if self.last_titlebar_click.0 == win_id
                            && now.saturating_sub(self.last_titlebar_click.1) <= 35
                        {
                            self.last_titlebar_click = (0, 0);
                            self.dragging_window_id = None;
                            self.toggle_maximize(win_id);
                        } else {
                            self.last_titlebar_click = (win_id, now);
                            self.dragging_window_id = Some(win_id);
                            self.drag_offset_x = x - win_x;
                            self.drag_offset_y = y - win_y;
                            let size = self
                                .windows
                                .iter()
                                .flatten()
                                .find(|window| window.id == win_id)
                                .map(|window| (window.total_w(), window.total_h()))
                                .unwrap_or((1, 1));
                            if crate::kernel::preferences::glassy_enabled() {
                                if let Some(glassy) = self.glassy.as_mut() {
                                    glassy.window_drag_begin(
                                        win_id,
                                        (x, y),
                                        (win_x, win_y),
                                        size,
                                        crate::drivers::pit::ticks_to_millis(now),
                                    );
                                }
                            }
                        }
                    }
                    WindowHitArea::ResizeBorder(edge) => {
                        if let Some(w) = self.windows.iter().flatten().find(|w| w.id == win_id) {
                            self.resize_gesture = Some(ResizeGesture {
                                id: win_id,
                                edge,
                                x,
                                y,
                                wx: w.x,
                                wy: w.y,
                                ww: w.client_w,
                                wh: w.client_h,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub(crate) fn mark_scene_dirty(&mut self) {
        self.scene_dirty = true;
    }

    pub(crate) fn close_panels(&mut self) {
        self.panel = desktop::Panel::Closed;
        self.mark_scene_dirty();
    }

    /// Render the complete scene after a window or compositor state change.
    pub fn render_frame(&mut self) {
        if self.defer_render {
            // Event handlers run under the compositor lock during a service
            // pass; the pass presents once at the end.
            self.scene_dirty = true;
            return;
        }
        if self.running {
            self.draw(false);
        }
    }

    fn draw(&mut self, desktop_only: bool) {
        // A draw pass never re-enters itself: anything it triggers (window
        // reaping, focus restoration) only marks the scene dirty.
        let started_ns = crate::drivers::pit::monotonic_nanos();
        let prev_frames = self.frame_count;
        let previous = self.defer_render;
        self.defer_render = true;
        self.draw_inner(desktop_only);
        self.defer_render = previous;
        // Bounded profiling: one line every 10 actually-rendered draw passes.
        if self.frame_count != prev_frames && self.frame_count % 10 == 0 {
            let elapsed_us =
                crate::drivers::pit::monotonic_nanos().saturating_sub(started_ns) / 1_000;
            crate::drivers::serial::print("[COMPOSITOR] frame=");
            crate::drivers::serial::print_u64(self.frame_count);
            crate::drivers::serial::print(" total_us=");
            crate::drivers::serial::print_u64(elapsed_us);
            crate::drivers::serial::println("");
        }
    }

    fn draw_inner(&mut self, desktop_only: bool) {
        if !self.running {
            return;
        }
        self.reap_client_windows();

        let preference_generation = crate::kernel::preferences::generation();
        if preference_generation != self.preference_generation {
            self.preference_generation = preference_generation;
            self.scene_dirty = true;
            // Pick up dock changes made by other apps (the Settings app
            // shares the same keys). Never overwrite an unsaved local edit.
            if !self.pending_dock_save {
                self.load_dock_pins();
            }
        }

        let refresh_hz = desktop::current_refresh_hz();
        let tick = self.animation_tick_with_hz(refresh_hz);
        let prev_tick = self.rendered_tick;
        let elapsed = tick
            .saturating_sub(prev_tick)
            .min(desktop::DOCK_LIFT as u64) as u8;
        let next_dock =
            desktop::Dock::collect(self.width, &self.windows, &self.dock_pins[..self.dock_pin_count]);
        let dock_layout_changed = next_dock != self.dock;
        if dock_layout_changed {
            self.dock = next_dock;
            self.dock_lift.fill(0);
            self.dock_bounce.fill(0);
        }
        if let desktop::Panel::DockWindows(item, page) = self.panel {
            self.panel = desktop::window_panel(item, page, &self.windows);
        }
        let prev_lift = self.dock_lift;
        self.cursor.grabbing = self.dragging_window_id.is_some();
        self.cursor.monochrome = self.panel.is_power();
        let now_pit = crate::drivers::pit::get_ticks();
        let now_ms = crate::drivers::pit::ticks_to_millis(now_pit);
        let (reduce_motion, high_contrast) = crate::kernel::preferences::accessibility_flags();
        let accessibility = (reduce_motion, high_contrast);
        let accessibility_changed = self.last_accessibility != Some(accessibility);
        self.last_accessibility = Some(accessibility);
        // Glassy only feeds the dock lift/bounce and dock chrome here, so do
        // not run its full subengine frame for a pass that cannot affect
        // them. The gate stays open while the pointer is in the dock's
        // animated region, the lift/bounce is still settling, a window drag
        // is active, the dock layout changed, or accessibility styling did.
        let pointer_near_dock = desktop::animated_regions(self.width, self.height, &self.dock)[1]
            .contains(self.cursor.x, self.cursor.y);
        let lift_settling = self.dock_lift.iter().any(|&value| value != 0)
            || self.dock_bounce.iter().any(|&value| value != 0)
            || self
                .glassy
                .as_ref()
                .is_some_and(|glassy| glassy.dock_is_bouncing());
        let glassy_enabled = crate::kernel::preferences::glassy_enabled();
        if !glassy_enabled {
            glassy_bridge::clear_dock_chrome();
        }
        let glassy_needed = glassy_enabled
            && (pointer_near_dock
                || lift_settling
                || self.dragging_window_id.is_some()
                || dock_layout_changed
                || accessibility_changed);
        if glassy_enabled {
            if let Some(glassy) = self.glassy.as_mut() {
                if glassy_needed {
                    if let Some(lift) = glassy.frame(
                        self.width,
                        self.height,
                        &self.cursor,
                        &self.dock,
                        &self.windows,
                        &self.dock_pins[..self.dock_pin_count],
                        self.focused_window_id,
                        self.mouse_buttons,
                        now_ms,
                        reduce_motion,
                        high_contrast,
                    ) {
                        self.dock_lift.copy_from_slice(lift);
                    } else {
                        desktop::update_dock_lift(
                            self.width,
                            self.height,
                            &self.cursor,
                            &self.dock,
                            &mut self.dock_lift,
                            elapsed,
                        );
                    }
                }
            } else {
                desktop::update_dock_lift(
                    self.width,
                    self.height,
                    &self.cursor,
                    &self.dock,
                    &mut self.dock_lift,
                    elapsed,
                );
            }
        } else {
            desktop::update_dock_lift(
                self.width,
                self.height,
                &self.cursor,
                &self.dock,
                &mut self.dock_lift,
                elapsed,
            );
        }
        self.rendered_tick = tick;

        let cursor_state = (
            self.cursor.x,
            self.cursor.y,
            self.cursor.grabbing,
            self.cursor.monochrome,
        );
        let cursor_moved = cursor_state != self.last_cursor;
        let lift_changed = self.dock_lift != prev_lift;
        let dock_hover = desktop::hovered_dock_icon(
            self.width,
            self.height,
            &self.dock,
            &self.dock_lift,
            &self.cursor,
        );
        let dock_changed = lift_changed || dock_hover != self.hovered_dock_icon;
        let panel_area = desktop::panel_region(self.width, self.height, self.panel);
        let old_panel_area = desktop::panel_region(self.width, self.height, self.painted_panel);
        let panel_hover_changed = cursor_moved
            && (panel_area.contains(self.cursor.x, self.cursor.y)
                || panel_area.contains(self.last_cursor.0, self.last_cursor.1));
        let half_hz = (refresh_hz / 2).max(1);
        let blink_changed = (tick / half_hz) != (prev_tick / half_hz);
        let mut window_animating = false;
        let mut panel_animating = false;
        let mut restore_focus = false;
        for win in self.windows.iter_mut().flatten() {
            if win.is_visible && !win.is_minimized {
                if win.anim_step < 8 {
                    win.anim_step = (win.anim_step + 1).min(8);
                    window_animating = true;
                    if win.minimizing && win.anim_step == 8 {
                        win.is_minimized = true;
                        win.minimizing = false;
                        restore_focus = true;
                    }
                }
                if win.focus_pulse > 0 {
                    win.focus_pulse -= 1;
                    window_animating = true;
                }
            }
        }
        if restore_focus {
            self.focus_highest_window();
        }
        let mut dock_bouncing = desktop::step_dock_squish(matches!(self.panel, desktop::Panel::DockMenu(_, _)));
        let mut effective_lift = self.dock_lift;
        if glassy_enabled {
            if let Some(glassy) = self.glassy.as_ref() {
                // The launch bounce lives in the Glassy dock spring now.
                dock_bouncing = glassy.dock_is_bouncing();
            }
        } else {
            for i in 0..self.dock.len {
                let b = self.dock_bounce[i];
                if b > 0 {
                    self.dock_bounce[i] = b - 1;
                    let wave = match b % 8 {
                        0 => 0,
                        1 | 7 => 4,
                        2 | 6 => 8,
                        _ => 11,
                    };
                    effective_lift[i] = effective_lift[i]
                        .saturating_add(wave)
                        .min(desktop::DOCK_LIFT + 6);
                    dock_bouncing = true;
                }
            }
        }
        // Panel spring: opening slides up with a slight overshoot; closing
        // slides back down before the panel is retired. Reopening mid-close
        // reverses the same spring instead of restarting it.
        let panel_changed = self.panel != self.painted_panel;
        if panel_changed || self.panel_closing {
            if self.panel == desktop::Panel::Closed {
                if !self.panel_closing {
                    self.panel_closing = true;
                    self.panel_anim_step = 0;
                }
                if self.panel_anim_step < desktop::PANEL_CLOSE_STEPS {
                    self.panel_anim_step += 1;
                    panel_animating = true;
                } else {
                    self.panel_closing = false;
                    self.painted_panel = desktop::Panel::Closed;
                    self.panel_anim_step = desktop::PANEL_OPEN_STEPS;
                }
            } else {
                if panel_changed && !self.panel_closing {
                    self.panel_anim_step = 0;
                }
                self.panel_closing = false;
                self.painted_panel = self.panel;
                if self.panel_anim_step < desktop::PANEL_OPEN_STEPS {
                    self.panel_anim_step += 1;
                    panel_animating = true;
                }
            }
        }
        desktop::set_panel_anim(self.panel_anim_step, self.panel_closing);
        if let Some((wid, sx, sy, sw, sh, sstate, finished)) = crate::glassy::subengines::snap_fluid::step_snap_spring() {
            if let Some(win) = self.windows.iter_mut().flatten().find(|w| w.id == wid) {
                win.x = sx;
                win.y = sy;
                win.client_w = sw;
                win.client_h = sh;
                win.snap_state = sstate;
                if finished {
                    win.client_event([client::EVENT_RESIZE, sw as u32, sh as u32, 0]);
                }
            }
            self.scene_dirty = true;
        }
        let force_scene = !desktop_only
            || self.scene_dirty
            || window_animating
            || panel_animating
            || crate::ui::bar::has_active_animation()
            || crate::glassy::subengines::snap_fluid::has_active_animation()
            || crate::glassy::subengines::tray_fluid::has_active_animation()
            || dock_bouncing
            || dock_layout_changed
            || self.client_frame_pending
            || self.present_damage.is_some()
            || panel_changed
            || self.panel.is_power()
            || self.painted_panel.is_power();

        let _dt_ms = motion::begin_frame_dt_ms(now_pit);
        let alt_tab_active = self.alt_tab_until > now_pit;
        let toast_active = !crate::kernel::desktop_lock::is_locked()
            && crate::kernel::desktop_services::latest_toast(now_pit).is_some();
        // Remember where the overlays were so the frame that hides them
        // repaints their pixels, even though nothing else changed.
        let alt_tab_was_shown = self.alt_tab_shown;
        let toast_was_shown = self.toast_shown;
        self.alt_tab_shown = alt_tab_active;
        self.toast_shown = toast_active;
        let lock_animating =
            crate::kernel::desktop_lock::is_locked() && lock_screen::needs_animation_frame();
        let force_scene = force_scene
            || lock_animating
            || alt_tab_active
            || toast_active
            || alt_tab_was_shown
            || toast_was_shown;

        if !force_scene && !cursor_moved && !dock_changed && !blink_changed {
            return;
        }

        let dirty_win_id = self.client_dirty_window.take();
        let dirty_multi = self.client_dirty_multi;
        self.client_dirty_multi = false;
        let was_client_pending = self.client_frame_pending;
        self.client_frame_pending = false;
        self.frame_count = self.frame_count.saturating_add(1);
        self.last_cursor = cursor_state;
        self.hovered_dock_icon = dock_hover;

        if !force_scene && cursor_moved && !dock_changed && !blink_changed && !panel_hover_changed {
            let previous_pointer = self.cursor.saved_bounds();
            self.cursor.restore(&mut self.back_buffer);
            self.cursor.draw(&mut self.back_buffer);
            self.present_frame(&[previous_pointer, self.cursor.bounds()]);
            return;
        }

        if crate::ui::card::needs_refresh() {
            self.scene_dirty = true;
        }
        let [bar, dock] = desktop::animated_regions(self.width, self.height, &self.dock);

        if desktop_only
            && !self.scene_dirty
            && !was_client_pending
            && !blink_changed
            && !panel_changed
            && !dock_changed
            && !dock_layout_changed
            && !window_animating
            && self.panel == desktop::Panel::Closed
            && self.painted_panel == desktop::Panel::Closed
            && !alt_tab_active
            && !toast_active
        {
            if let Some((damage, id)) = self.present_damage.zip(self.dragging_window_id) {
                let overlaps_other = self.windows.iter().flatten().any(|window| {
                    window.id != id
                        && window.is_visible
                        && !window.is_minimized
                        && window.damage_rect().intersects(&damage)
                });
                let overlaps_card =
                    desktop_card_region(self.width, self.height).is_some_and(|card| card.intersects(&damage));
                if !overlaps_other
                    && !overlaps_card
                    && !bar.intersects(&damage)
                    && !dock.intersects(&damage)
                {
                    if let Some(window) =
                        self.windows.iter().flatten().find(|window| window.id == id)
                    {
                        let previous_pointer = self.cursor.saved_bounds();
                        self.cursor.restore(&mut self.back_buffer);
                        Wallpaper::restore_regions(&mut self.back_buffer, &[damage]);
                        desktop::render_live_aurora_stars_region(
                            &mut self.back_buffer,
                            tick,
                            &[damage],
                        );
                        window.render_decorations(&mut self.back_buffer);
                        window.render_content(&mut self.back_buffer);
                        self.cursor.draw(&mut self.back_buffer);
                        self.present_frame(&[damage, previous_pointer, self.cursor.bounds()]);
                        self.present_damage = None;
                        return;
                    }
                }
            }
        }

        // Fast-path single client window commit: only repaint & flush that window's client rect
        if desktop_only
            && was_client_pending
            && !crate::kernel::desktop_lock::is_locked()
            && !dirty_multi
            && self.present_damage.is_none()
            && !self.scene_dirty
            && !panel_changed
            && !dock_changed
            && !dock_layout_changed
            && !blink_changed
            && !window_animating
            && self.panel == desktop::Panel::Closed
            && self.painted_panel == desktop::Panel::Closed
            && !alt_tab_active
            && !toast_active
        {
            if let Some(win_id) = dirty_win_id {
                if let Some(target_idx) = self.windows.iter().position(|w| {
                    w.as_ref()
                        .is_some_and(|w| w.id == win_id && w.is_visible && !w.is_minimized)
                }) {
                    let target_win = self.windows[target_idx].as_ref().unwrap();
                    let crect = target_win.client_rect();
                    let chrome_clear =
                        crect.intersection(&bar).is_none() && crect.intersection(&dock).is_none();
                    let occluded_above = self.windows.iter().flatten().any(|other| {
                        other.id != win_id
                            && other.is_visible
                            && !other.is_minimized
                            && other.z_order > target_win.z_order
                            && other.damage_rect().intersects(&crect)
                    });
                    let card_intersects = desktop_card_region(self.width, self.height)
                        .is_some_and(|card| card.intersects(&crect));
                    let occluded_below = target_win.is_glass
                        && (card_intersects
                            || self.windows.iter().flatten().any(|other| {
                                other.id != win_id
                                    && other.is_visible
                                    && !other.is_minimized
                                    && other.z_order < target_win.z_order
                                    && other.damage_rect().intersects(&crect)
                            }));
                    if chrome_clear && !occluded_above && !occluded_below {
                        let previous_pointer = self.cursor.saved_bounds();
                        self.cursor.restore(&mut self.back_buffer);
                        if target_win.is_glass {
                            Wallpaper::restore_regions(&mut self.back_buffer, &[crect]);
                            desktop::render_live_aurora_stars_region(
                                &mut self.back_buffer,
                                tick,
                                &[crect],
                            );
                        }
                        target_win.render_content(&mut self.back_buffer);
                        self.cursor.draw(&mut self.back_buffer);
                        self.present_frame(&[crect, previous_pointer, self.cursor.bounds()]);
                        return;
                    }
                }
            }
        }

        let windows_overlap_chrome = self.windows.iter().flatten().any(|w| {
            w.is_visible && !w.is_minimized && {
                let d = w.damage_rect();
                [bar, dock, panel_area, old_panel_area]
                    .iter()
                    .any(|area| d.intersection(area).is_some())
            }
        });

        if desktop_only
            && !force_scene
            && !windows_overlap_chrome
            && !dock_changed
            && !panel_changed
            && !crate::kernel::desktop_lock::is_locked()
            && self.panel == desktop::Panel::Closed
            && self.painted_panel == desktop::Panel::Closed
        {
            let previous_pointer = self.cursor.saved_bounds();
            self.cursor.restore(&mut self.back_buffer);
            Wallpaper::restore_regions(&mut self.back_buffer, &[bar]);
            let active_title = self
                .windows
                .iter()
                .flatten()
                .find(|w| w.is_focused && w.is_visible && !w.is_minimized)
                .map(|w| w.title_str());
            desktop::render_top_bar(&mut self.back_buffer, tick, self.focused_window_id, active_title);
            self.cursor.draw(&mut self.back_buffer);
            self.present_frame(&[bar, previous_pointer, self.cursor.bounds()]);
        } else if desktop_only
            && !force_scene
            && !windows_overlap_chrome
            && !crate::kernel::desktop_lock::is_locked()
        {
            let previous_pointer = self.cursor.saved_bounds();
            self.cursor.restore(&mut self.back_buffer);
            Wallpaper::restore_regions(
                &mut self.back_buffer,
                &[bar, dock, old_panel_area, panel_area],
            );
            desktop::render_live_aurora_stars_region(
                &mut self.back_buffer,
                tick,
                &[bar, dock, old_panel_area, panel_area],
            );
            let active_title = self
                .windows
                .iter()
                .flatten()
                .find(|w| w.is_focused && w.is_visible && !w.is_minimized)
                .map(|w| w.title_str());
            desktop::render_desktop_shell(
                &mut self.back_buffer,
                tick,
                &self.dock,
                &effective_lift,
                &self.windows,
                &self.cursor,
                self.focused_window_id,
                active_title,
                self.panel,
            );
            desktop::render_panel(
                &mut self.back_buffer,
                self.painted_panel,
                &self.cursor,
                &self.windows,
            );
            self.cursor.draw(&mut self.back_buffer);
            self.present_frame(&[
                bar,
                dock,
                old_panel_area,
                panel_area,
                previous_pointer,
                self.cursor.bounds(),
            ]);
        } else {
            let previous_pointer = self.cursor.saved_bounds();
            CompositorPipeline::render_scene(
                &mut self.back_buffer,
                &self.windows,
                &mut self.cursor,
                tick,
                &self.dock,
                &effective_lift,
                self.painted_panel,
            );
            if crate::kernel::desktop_lock::is_locked() {
                crate::ui::lock::render(&mut self.back_buffer, self.mouse_x, self.mouse_y);
                #[cfg(feature = "dev-os")]
                pipeline::CompositorPipeline::render_dev_watermark(&mut self.back_buffer);
                self.cursor.draw(&mut self.back_buffer);
            } else if self.drag_snap_preview.is_some()
                || alt_tab_active
                || toast_active
                || crate::net::voidgate_builtin::pending_prompt().is_some()
            {
                self.cursor.restore(&mut self.back_buffer);
                if let Some(zone) = self.drag_snap_preview {
                    desktop::render_snap_preview(&mut self.back_buffer, zone, tick);
                }
                if alt_tab_active {
                    desktop::render_alt_tab_strip(
                        &mut self.back_buffer,
                        &self.windows,
                        self.focused_window_id,
                    );
                }
                if toast_active {
                    desktop::render_toast_overlay(&mut self.back_buffer, now_pit);
                }
                if crate::net::voidgate_builtin::pending_prompt().is_some() {
                    desktop::render_voidgate_prompt_modal(
                        &mut self.back_buffer,
                        self.mouse_x,
                        self.mouse_y,
                    );
                }
                self.cursor.draw(&mut self.back_buffer);
            }
            // Present only the regions this frame can have changed when the
            // scene is stable. Window animations, client commits and scene
            // changes still present the whole screen; chrome animations, the
            // twinkling stars and overlays are covered by their own regions.
            let partial = desktop_only
                && !crate::kernel::desktop_lock::is_locked()
                && crate::net::voidgate_builtin::pending_prompt().is_none()
                && !window_animating
                && !self.scene_dirty
                && !was_client_pending
                && self.present_damage.is_none()
                && !dock_layout_changed
                && !self.panel.is_power()
                && !self.painted_panel.is_power();
            if partial {
                let screen = Rect::new(0, 0, self.width, self.height);
                let mut damage = DamageList::new();
                desktop::star_damage(self.width, self.height, &mut damage);
                damage.push(bar);
                damage.push(dock);
                damage.push_clipped(expand_rect(old_panel_area, 40), screen);
                damage.push_clipped(expand_rect(panel_area, 40), screen);
                damage.push_clipped(previous_pointer, screen);
                damage.push_clipped(self.cursor.bounds(), screen);
                if alt_tab_active || alt_tab_was_shown {
                    if let Some(region) =
                        desktop::alt_tab_region(self.width, self.height, &self.windows)
                    {
                        damage.push_clipped(region, screen);
                    }
                }
                if toast_active || toast_was_shown {
                    if let Some(region) = desktop::toast_region(self.width, self.height) {
                        damage.push_clipped(region, screen);
                    }
                }
                if let Some(card) = desktop_card_region(self.width, self.height) {
                    damage.push(card);
                }
                self.present_frame(damage.as_slice());
            } else {
                self.present_frame(&[Rect::new(0, 0, self.width, self.height)]);
            }
        }
        self.present_damage = None;
        self.scene_dirty = false;
        if !self.panel_closing {
            self.painted_panel = self.panel;
        }
    }

    fn animation_tick_with_hz(&self, hz: u64) -> u64 {
        let elapsed = crate::drivers::pit::get_ticks().wrapping_sub(self.animation_start);
        crate::drivers::pit::ticks_to_millis(elapsed).saturating_mul(hz.clamp(30, 240)) / 1_000
    }

    #[allow(dead_code)]
    fn animation_tick(&self) -> u64 {
        self.animation_tick_with_hz(desktop::current_refresh_hz())
    }

    /// Copy damaged rectangles from the back buffer to the active display.
    fn present_frame(&self, regions: &[Rect]) {
        if !self.back_buffer.is_valid() {
            return;
        }

        // Virtio-GPU owns the scanout once initialized; present only the
        // damaged span and skip both VGA port-I/O vblank polling and redundant
        // copies to the inactive Bochs/GOP framebuffer.
        if crate::drivers::virtio_gpu::is_ready() {
            let stride = self.back_buffer.stride;
            let height = self.back_buffer.height;
            if let Some(length) = stride.checked_mul(height) {
                // SAFETY: the surface is valid and its allocation covers
                // stride*height u32 pixels.
                let pixels =
                    unsafe { core::slice::from_raw_parts(self.back_buffer.pixels, length) };
                if crate::drivers::virtio_gpu::present_regions(
                    pixels,
                    self.back_buffer.width as u32,
                    self.back_buffer.height as u32,
                    regions,
                ) {
                    return;
                }
            }
        }

        let copy = |fb: *mut u32, width: usize, height: usize, pitch: usize| {
            if width == 0 || height == 0 || pitch < width || pitch.checked_mul(height).is_none() {
                return;
            }
            let screen = Rect::new(
                0,
                0,
                self.back_buffer.width.min(width),
                self.back_buffer.height.min(height),
            );
            for rect in regions {
                if let Some(rect) = rect.intersection(&screen) {
                    let x = rect.x as usize;
                    for row in rect.y as usize..rect.bottom() as usize {
                        unsafe {
                            let src = self
                                .back_buffer
                                .pixels
                                .add(row * self.back_buffer.stride + x);
                            let dst = fb.add(row * pitch + x);
                            core::ptr::copy_nonoverlapping(src, dst, rect.w);
                        }
                    }
                }
            }
        };
        let v = VIDEO.lock();
        if v.available && !v.fb_ptr.is_null() {
            copy(v.fb_ptr, v.width, v.height, v.pitch);
        }
    }

    /// Setup test demo surfaces for window manager diagnostics ('compositor demo')
    pub fn setup_demo_windows(&mut self) {
        if self.window_count() > 0 {
            return;
        }

        if let Some(id) = self.create_window("Aegis Terminal", 40, 50, 360, 210) {
            if let Some(win) = self.get_window_mut(id) {
                win.surface.fill_rect(Rect::new(0, 0, 360, 210), 0xFF140B24);
                win.surface
                    .draw_text(10, 10, "Aegis Terminal [Surface]", 0xFF2ED573, 0, true);
            }
        }

        if let Some(id) = self.create_window("System Monitor", 420, 80, 340, 220) {
            if let Some(win) = self.get_window_mut(id) {
                win.surface.fill_rect(Rect::new(0, 0, 340, 220), 0xFF0F172A);
                win.surface
                    .draw_text(10, 10, "System Monitor [Surface]", 0xFF38BDF8, 0, true);
            }
        }

        if let Some(id) = self.create_window("About PurpleOS", 200, 250, 380, 160) {
            if let Some(win) = self.get_window_mut(id) {
                win.surface.fill_rect(Rect::new(0, 0, 380, 160), 0xFF1C1033);
                win.surface
                    .draw_text(10, 12, "About PurpleOS [Surface]", 0xFFC084FC, 0, true);
            }
        }
    }

    pub fn get_window_mut(&mut self, id: usize) -> Option<&mut Window> {
        self.windows.iter_mut().flatten().find(|w| w.id == id)
    }

    /// Fill status string into buffer for `/dev/compositor` read
    pub fn format_status(&self, buf: &mut [u8]) -> usize {
        let win_cnt = self.window_count();
        let running_str = if self.running { "ACTIVE" } else { "STOPPED" };

        let mut temp = [0u8; 256];
        let mut pos = 0;

        let append_str = |dest: &mut [u8], pos: &mut usize, s: &str| {
            for b in s.bytes() {
                if *pos < dest.len() {
                    dest[*pos] = b;
                    *pos += 1;
                }
            }
        };

        let append_u64 = |dest: &mut [u8], pos: &mut usize, mut val: u64| {
            if val == 0 {
                if *pos < dest.len() {
                    dest[*pos] = b'0';
                    *pos += 1;
                }
                return;
            }
            let mut tmp = [0u8; 20];
            let mut i = 0;
            while val > 0 && i < 20 {
                tmp[i] = b'0' + (val % 10) as u8;
                val /= 10;
                i += 1;
            }
            for j in 0..i {
                if *pos < dest.len() {
                    dest[*pos] = tmp[i - 1 - j];
                    *pos += 1;
                }
            }
        };

        append_str(&mut temp, &mut pos, "PurpleOS Native Compositor Engine\n");
        append_str(&mut temp, &mut pos, "Status:       ");
        append_str(&mut temp, &mut pos, running_str);
        append_str(&mut temp, &mut pos, "\nResolution:   ");
        append_u64(&mut temp, &mut pos, self.width as u64);
        append_str(&mut temp, &mut pos, "x");
        append_u64(&mut temp, &mut pos, self.height as u64);
        append_str(&mut temp, &mut pos, "@32bpp\n");
        append_str(&mut temp, &mut pos, "Windows:      ");
        append_u64(&mut temp, &mut pos, win_cnt as u64);
        append_str(
            &mut temp,
            &mut pos,
            "\nDoubleBuffer: RAM back buffer and linear framebuffer\n",
        );
        append_str(&mut temp, &mut pos, "Graphics:     ");
        append_str(&mut temp, &mut pos, aegis3d::backend_label());
        append_str(&mut temp, &mut pos, " (");
        append_str(&mut temp, &mut pos, aegis3d::acceleration_label());
        append_str(&mut temp, &mut pos, ")\n");
        append_str(&mut temp, &mut pos, "Cursor:       Software overlay\n");
        append_str(
            &mut temp,
            &mut pos,
            "Desktop:      Purple Desktop UI (Purple Bar & Purple Dock)\n",
        );
        append_str(
            &mut temp,
            &mut pos,
            "VFS Node:     /dev/compositor, /dev/fb0\n",
        );

        let copy_len = pos.min(buf.len());
        buf[..copy_len].copy_from_slice(&temp[..copy_len]);
        copy_len
    }
}

pub static COMPOSITOR: Spinlock<CompositorEngine> = Spinlock::new(CompositorEngine::new());

// Lock discipline: interrupt handlers never take `COMPOSITOR` (the mouse IRQ
// only queues pointer events, and the keyboard path runs in the shell task).
// All critical sections are therefore task context; event handling defers its
// renders so a service pass composes and presents once instead of once per
// event.

/// Owner task id of the currently focused window, if any. Used to gate
/// the raw global input syscalls to the focused window's owner (or a
/// same-uid task / SYS_ADMIN), so apps cannot snoop or steal keystrokes
/// addressed to another user's window.
pub fn focused_owner_tid() -> Option<u32> {
    let comp = COMPOSITOR.lock();
    let fid = comp.focused_window_id?;
    comp.windows
        .iter()
        .flatten()
        .find(|w| w.id == fid)
        .and_then(|w| w.owner)
}

pub fn init() {
    COMPOSITOR.lock().init();
}

pub fn start() {
    COMPOSITOR.lock().start();
}

pub fn stop() {
    COMPOSITOR.lock().stop();
}

pub fn is_running() -> bool {
    COMPOSITOR_RUNNING.load(Ordering::Relaxed)
}

pub fn handle_mouse_event(x: i32, y: i32, detail: u32) {
    if !is_running() {
        return;
    }
    let mut queue = POINTER_EVENTS.lock();
    let (events, count) = &mut *queue;
    let event = (x, y, detail);
    if *count > 0 && events[*count - 1].2 == detail && (detail >> 8) == 0 {
        events[*count - 1] = event;
    } else if *count < events.len() {
        events[*count] = event;
        *count += 1;
    } else {
        // Keep the final button state so overflow cannot leave a drag stuck.
        events[*count - 1] = event;
    }
}

/// Service pointer input and draw at most once per animation tick.
pub fn service() {
    if !is_running() {
        crate::kernel::task::reap_native();
        return;
    }
    let mut compositor = COMPOSITOR.lock();
    let has_pointer = POINTER_EVENTS.lock().1 > 0;
    if !compositor.running
        || (!has_pointer
            && !compositor.client_frame_pending
            && !compositor.scene_dirty
            && compositor.animation_tick() == compositor.rendered_tick)
    {
        return;
    }
    let (events, count) = {
        let mut queue = POINTER_EVENTS.lock();
        let snapshot = *queue;
        queue.1 = 0;
        snapshot
    };
    compositor.reap_client_windows();
    compositor.defer_render = true;
    for &(x, y, buttons) in &events[..count] {
        compositor.handle_mouse_event(x, y, buttons);
    }
    compositor.defer_render = false;
    compositor.reap_client_windows();
    compositor.draw(true);
    let power = compositor.pending_power.take();
    let power_profile = compositor.pending_power_profile.take();
    let launch = compositor.pending_launch.take();
    let lock_enter = core::mem::take(&mut compositor.pending_lock_enter);
    let dock_save = if compositor.pending_dock_save {
        compositor.pending_dock_save = false;
        Some((compositor.dock_pins, compositor.dock_pin_count))
    } else {
        None
    };
    drop(compositor);
    if lock_enter {
        let _ = crate::kernel::desktop_lock::key(b'\r');
        COMPOSITOR.lock().mark_scene_dirty();
    }
    if let Some((pins, count)) = dock_save {
        match save_dock_pins(&pins[..count]) {
            Ok(true) => {}
            Ok(false) => {
                let _ = crate::kernel::desktop_services::notify(
                    "Dock changes are session-only",
                    "The desktop preferences could not be written to disk right now.",
                    crate::kernel::desktop_services::NotificationLevel::Warning,
                );
            }
            Err(reason) => {
                let _ = crate::kernel::desktop_services::notify(
                    "Could not save dock",
                    reason,
                    crate::kernel::desktop_services::NotificationLevel::Error,
                );
            }
        }
    }
    if let Some(profile) = power_profile {
        let value = [b'0' + profile.min(2)];
        let _ = crate::kernel::preferences::set(b"desktop.power.profile", &value);
        crate::kernel::cpu_power::apply(profile);
        COMPOSITOR.lock().mark_scene_dirty();
    }
    if let Some(id) = launch {
        if let Err(reason) = crate::kernel::app_runtime::launch(id.as_str()) {
            let mut compositor = COMPOSITOR.lock();
            compositor.panel = desktop::Panel::AppError(reason);
            compositor.draw(false);
        }
    }
    if let Some(action) = power {
        const POWER_ANIM_STEPS: usize = 16;
        for step in 0..POWER_ANIM_STEPS {
            {
                let mut compositor = COMPOSITOR.lock();
                let engine = &mut *compositor;
                let screen = Rect::new(0, 0, engine.width, engine.height);
                engine.cursor.restore(&mut engine.back_buffer);
                Wallpaper::restore_regions(&mut engine.back_buffer, &[screen]);
                CompositorPipeline::render_scene(
                    &mut engine.back_buffer,
                    &engine.windows,
                    &mut engine.cursor,
                    engine.rendered_tick,
                    &engine.dock,
                    &engine.dock_lift,
                    desktop::Panel::Closed,
                );
                desktop::render_power_transition(
                    &mut engine.back_buffer,
                    action,
                    step,
                    POWER_ANIM_STEPS,
                );
                engine.present_frame(&[screen]);
            }
            crate::drivers::pit::delay_ms(35);
        }
        if let Err(reason) = crate::kernel::power::execute(action) {
            crate::drivers::serial::print("Power: request cancelled: ");
            crate::drivers::serial::println(reason);
            let mut compositor = COMPOSITOR.lock();
            compositor.panel = desktop::Panel::PowerError(reason);
            compositor.mark_scene_dirty();
            compositor.draw(false);
        }
    }
    crate::kernel::task::reap_native();
}

pub fn create_window(title: &str, x: i32, y: i32, w: usize, h: usize) -> Option<usize> {
    COMPOSITOR.lock().create_window(title, x, y, w, h)
}

pub fn close_window(id: usize) -> bool {
    COMPOSITOR.lock().close_window(id)
}

pub fn focus_window(id: usize) -> bool {
    COMPOSITOR.lock().focus_window(id)
}

pub fn move_window(id: usize, x: i32, y: i32) -> bool {
    COMPOSITOR.lock().move_window(id, x, y)
}

pub fn set_video_mode(width: usize, height: usize) -> Result<(), &'static str> {
    COMPOSITOR.lock().set_video_mode(width, height)
}

pub fn render_frame() {
    COMPOSITOR.lock().render_frame();
}

/// Read-only Glassy Engine query for the GUI ABI.
///
/// Exposes material samples, capability tiers and profile information to
/// native applications without handing them engine resources. Returns the
/// number of bytes written to `output`.
pub fn glassy_query(
    op: u32,
    arg: u32,
    output: &mut [u32; glassy_bridge::GLASSY_RESPONSE_WORDS],
) -> Result<usize, &'static str> {
    let compositor = COMPOSITOR.lock();
    match compositor.glassy.as_ref() {
        Some(glassy) => glassy_bridge::query(glassy.engine(), op, arg, output),
        None => Err("Glassy Engine is not initialized"),
    }
}

pub fn setup_demo_windows() {
    COMPOSITOR.lock().setup_demo_windows();
}

pub fn format_status(buf: &mut [u8]) -> usize {
    COMPOSITOR.lock().format_status(buf)
}


/// Cycle keyboard focus to the next visible non-minimized window (Alt+Tab).
pub fn cycle_focus_next_window() -> bool {
    let mut engine = COMPOSITOR.lock();
    let mut ids = alloc::vec::Vec::new();
    for win in engine.windows.iter().flatten() {
        if win.is_visible && !win.is_minimized {
            ids.push(win.id);
        }
    }
    if ids.len() < 2 {
        return false;
    }
    let next_id = match engine.focused_window_id.and_then(|fid| ids.iter().position(|&id| id == fid)) {
        Some(pos) => ids[(pos + 1) % ids.len()],
        None => ids[0],
    };
    let next_idx = ids.iter().position(|&id| id == next_id).unwrap_or(0);
    crate::glassy::subengines::snap_fluid::trigger_switcher_glide(next_idx);
    engine.focus_window(next_id);
    engine.scene_dirty = true;
    true
}

/// Snap a window to left-half (`edge = -1`), right-half (`edge = 1`), or maximized (`edge = 0`).
pub fn snap_window_to_edge(window_id: usize, edge: i8) -> bool {
    let mut engine = COMPOSITOR.lock();
    let sw = engine.width;
    let sh = engine.height;
    let top = desktop::BAR_HEIGHT as i32;
    let avail_h = sh.saturating_sub(desktop::BAR_HEIGHT);
    if let Some(win) = engine.windows.iter_mut().flatten().find(|w| w.id == window_id) {
        let (nx, ny, nw, nh) = match edge {
            -1 => (0, top, sw / 2, avail_h),
            1 => ((sw / 2) as i32, top, sw - sw / 2, avail_h),
            _ => (0, top, sw, avail_h),
        };
        let cw = nw.max(320);
        let ch = nh.max(240);
        let sstate = match edge { -1 => 1, 1 => 2, _ => 3 };
        crate::glassy::subengines::snap_fluid::begin_snap(
            window_id, win.x, win.y, win.client_w, win.client_h, nx, ny, cw, ch, sstate,
        );
        engine.scene_dirty = true;
        return true;
    }
    false
}
