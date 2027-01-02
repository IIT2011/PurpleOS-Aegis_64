use super::{CompositorEngine, Window};
use crate::kernel::{posix, task, uaccess};

pub const EVENT_POINTER: u32 = 1;
pub const EVENT_KEY: u32 = 2;
pub const EVENT_FOCUS: u32 = 3;
pub const EVENT_CLOSE: u32 = 4;
pub const EVENT_RESIZE: u32 = 5;
pub const EVENT_OVERFLOW: u32 = 6;
pub const EVENT_MENU_ACTION: u32 = 7;
const EVENTS: usize = 32;
const WINDOWS_PER_TASK: usize = 4;

pub struct ClientEvents {
    buffer: [[u32; 4]; EVENTS],
    start: usize,
    len: usize,
    close: bool,
    dropped: bool,
}

impl ClientEvents {
    pub const fn new() -> Self {
        Self {
            buffer: [[0; 4]; EVENTS],
            start: 0,
            len: 0,
            close: false,
            dropped: false,
        }
    }

    pub fn push(&mut self, event: [u32; 4]) {
        if event[0] == EVENT_CLOSE {
            self.close = true;
            return;
        }
        if self.len > 0 && event[0] == EVENT_POINTER && (event[3] >> 8) == 0 {
            let previous = (self.start + self.len - 1) % EVENTS;
            if self.buffer[previous][0] == EVENT_POINTER && self.buffer[previous][3] == event[3] {
                self.buffer[previous] = event;
                return;
            }
        }
        if self.len == EVENTS {
            self.start = (self.start + 1) % EVENTS;
            self.len -= 1;
            self.dropped = true;
        }
        self.buffer[(self.start + self.len) % EVENTS] = event;
        self.len += 1;
    }

    /// Drop all queued events (lock-screen flush, U-03).
    pub fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
        self.close = false;
        self.dropped = false;
    }

    fn pop(&mut self) -> Option<[u32; 4]> {
        if core::mem::take(&mut self.close) {
            return Some([EVENT_CLOSE, 0, 0, 0]);
        }
        if core::mem::take(&mut self.dropped) {
            return Some([EVENT_OVERFLOW, 0, 0, 0]);
        }
        if self.len == 0 {
            return None;
        }
        let event = self.buffer[self.start];
        self.start = (self.start + 1) % EVENTS;
        self.len -= 1;
        Some(event)
    }
}

impl Window {
    pub(crate) fn client_event(&mut self, event: [u32; 4]) {
        if self.owner.is_some() {
            self.events.push(event);
        }
    }
}

impl CompositorEngine {
    pub(crate) fn create_client_window(
        &mut self,
        owner: Option<u32>,
        title: &str,
        width: usize,
        height: usize,
        is_csd: bool,
    ) -> Option<usize> {
        const FRAME: usize = super::window::BORDER_WIDTH * 2;
        let titlebar = if is_csd {
            0
        } else {
            super::window::TITLEBAR_HEIGHT
        };
        let top = super::desktop::BAR_HEIGHT + 16;
        let bottom = super::desktop::DOCK_HEIGHT + 24;
        let (_, _, aw, ah) = self.work_area();
        let max_w = self.width.saturating_sub(FRAME).min(aw.saturating_sub(2));
        let available_h = self
            .height
            .saturating_sub(top + bottom + titlebar + FRAME)
            .min(ah.saturating_sub(titlebar + 2));
        if !self.running
            || width < 80
            || height == 0
            || max_w < 80
            || available_h == 0
        {
            return None;
        }
        let width = width.min(max_w);
        let height = height.min(available_h);
        if let Some(id) = owner {
            if self
                .windows
                .iter()
                .flatten()
                .filter(|window| window.owner == Some(id))
                .count()
                >= WINDOWS_PER_TASK
            {
                return None;
            }
        }
        let existing = self
            .windows
            .iter()
            .flatten()
            .filter(|w| w.is_visible && !w.is_minimized)
            .count();
        let offset = (existing % 8) * 24;
        let x = ((self.width - width - FRAME) / 2 + offset).min(self.width - width - FRAME);
        let y = (top + (available_h - height) / 2 + offset)
            .min(self.height - height - titlebar - FRAME - 24);
        // U-03: a runtime-created window (owner = running app task)
        // must not steal keyboard focus from the user's current
        // window. Focus is restored to the previous window when one
        // is still visible; launch-created windows (owner None here,
        // user-gesture mediated) may still take focus.
        let prev_focus = self.focused_window_id;
        let id = self.create_window_with_mode(title, x as i32, y as i32, width, height, is_csd)?;
        let mut take_focus = true;
        if owner.is_some() {
            if let Some(prev) = prev_focus {
                if prev != id
                    && self
                        .windows
                        .iter()
                        .flatten()
                        .any(|w| w.id == prev && w.is_visible && !w.is_minimized)
                {
                    if let Some(new) = self.get_window_mut(id) {
                        new.is_focused = false;
                    }
                    if let Some(old) = self.get_window_mut(prev) {
                        old.is_focused = true;
                        // The new window's creation sent this client a
                        // focus-lost event before focus was restored.
                        old.client_event([EVENT_FOCUS, 1, 0, 0]);
                    }
                    self.focused_window_id = Some(prev);
                    take_focus = false;
                }
            }
        }
        let window = self.get_window_mut(id)?;
        window.owner = owner;
        if take_focus {
            window.client_event([EVENT_FOCUS, 1, 0, 0]);
        }
        Some(id)
    }

    /// U-03: on lock, drop every client's queued events and cancel
    /// in-progress drag/resize gestures so nothing stale is
    /// deliverable during (or resumed after) the lock.
    pub(crate) fn on_lock(&mut self) {
        for window in self.windows.iter_mut().flatten() {
            window.events.clear();
        }
        self.dragging_window_id = None;
        self.drag_offset_x = 0;
        self.drag_offset_y = 0;
    }

    pub(crate) fn reap_client_windows(&mut self) {
        let mut gone = [0; super::MAX_WINDOWS];
        let mut count = 0;
        for window in self.windows.iter().flatten() {
            if window.owner.is_some_and(|id| !task::native_alive(id)) {
                gone[count] = window.id;
                count += 1;
            }
        }
        for &id in &gone[..count] {
            self.close_window(id);
        }
    }

    pub(crate) fn client_pointer(&mut self, id: usize, x: i32, y: i32, detail: u32) {
        if let Some(window) = self.get_window_mut(id) {
            let rect = window.animated_client_rect();
            // Events can be forwarded while a button is held outside the
            // client area; clamp so the offsets never wrap when cast.
            let cx = (x - rect.x).clamp(0, window.client_w as i32) as u32;
            let cy = (y - rect.y).clamp(0, window.client_h as i32) as u32;
            window.client_event([EVENT_POINTER, cx, cy, detail]);
        }
    }
}

fn handle_locked_key(byte: u8) -> bool {
    // PIN derivation is deliberately outside the compositor lock.
    crate::kernel::desktop_lock::key(byte);
    let mut compositor = super::COMPOSITOR.lock();
    if compositor.running {
        compositor.mark_scene_dirty();
        compositor.render_frame();
    }
    true
}

pub fn keyboard(byte: u8, modifiers: u8) -> bool {
    use super::desktop::{Launcher, Panel};
    if crate::kernel::desktop_lock::is_locked() {
        return handle_locked_key(byte);
    }
    // Resolving a shortcut reads desktop preferences, so do it before taking
    // the compositor lock.
    let shortcut = crate::kernel::desktop_services::resolve_shortcut(byte, modifiers);
    let mut compositor = super::COMPOSITOR.lock();
    if !compositor.running {
        return false;
    }
    if crate::kernel::desktop_lock::is_locked() {
        drop(compositor);
        return handle_locked_key(byte);
    }
    match shortcut {
        Some(crate::kernel::desktop_services::DesktopAction::LockSession) => {
            if crate::kernel::desktop_lock::lock() {
                compositor.on_lock();
                compositor.panel = Panel::Closed;
                compositor.mark_scene_dirty();
                compositor.render_frame();
            }
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::NextWindow)
        | Some(crate::kernel::desktop_services::DesktopAction::PreviousWindow) => {
            let reverse = matches!(
                shortcut,
                Some(crate::kernel::desktop_services::DesktopAction::PreviousWindow)
            );
            if compositor.panel != Panel::Closed {
                compositor.panel = Panel::Closed;
            }
            compositor.cycle_window_focus(reverse);
            compositor.alt_tab_until = crate::drivers::pit::get_ticks().saturating_add(150);
            compositor.mark_scene_dirty();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::Launcher)
            if !compositor.panel.is_power() =>
        {
            compositor.panel = if matches!(compositor.panel, Panel::Applications(_)) {
                Panel::Closed
            } else {
                Panel::Applications(Launcher::NEW)
            };
            compositor.mark_scene_dirty();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::Overview) => {
            compositor.panel = if compositor.panel == Panel::Overview {
                Panel::Closed
            } else {
                Panel::Overview
            };
            compositor.mark_scene_dirty();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::QuickSettings) => {
            compositor.panel = match compositor.panel {
                Panel::QuickSettings | Panel::Detail(_) => Panel::Closed,
                _ => Panel::QuickSettings,
            };
            compositor.mark_scene_dirty();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::ShowNotifications) => {
            compositor.panel = if compositor.panel == Panel::Notifications {
                Panel::Closed
            } else {
                Panel::Notifications
            };
            compositor.mark_scene_dirty();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::ClipboardHistory) => {
            compositor.panel = if compositor.panel == Panel::Clipboard {
                Panel::Closed
            } else {
                Panel::Clipboard
            };
            compositor.mark_scene_dirty();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::TileWindows) => {
            let n = compositor.tile_all_windows();
            drop(compositor);
            if n > 0 {
                let _ = crate::kernel::desktop_services::notify(
                    "Windows tiled",
                    "Grid layout applied (Ctrl+Alt+T)",
                    crate::kernel::desktop_services::NotificationLevel::Info,
                );
            }
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::CascadeWindows) => {
            let n = compositor.cascade_windows();
            drop(compositor);
            if n > 0 {
                let _ = crate::kernel::desktop_services::notify(
                    "Windows cascaded",
                    "Windows stacked (Ctrl+Alt+C)",
                    crate::kernel::desktop_services::NotificationLevel::Info,
                );
            }
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::ShowDesktop) => {
            let hidden = compositor.toggle_show_desktop();
            drop(compositor);
            let _ = crate::kernel::desktop_services::notify(
                if hidden { "Desktop shown" } else { "Windows restored" },
                "Press Ctrl+Alt+D to toggle",
                crate::kernel::desktop_services::NotificationLevel::Info,
            );
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::SnapLeft) => {
            let _ = compositor.snap_focused_half(true);
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::SnapRight) => {
            let _ = compositor.snap_focused_half(false);
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::ToggleMaximize) => {
            let _ = compositor.toggle_maximize_focused();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::ToggleFocusMode) => {
            // Toggling and queueing the notification touch their own state,
            // not the compositor's: do them with COMPOSITOR released.
            drop(compositor);
            let enabled = crate::kernel::desktop_services::toggle_focus_mode();
            let _ = crate::kernel::desktop_services::notify(
                if enabled {
                    "Focus mode enabled"
                } else {
                    "Focus mode disabled"
                },
                if enabled {
                    "Notifications are muted while you work."
                } else {
                    "Notifications are visible again."
                },
                crate::kernel::desktop_services::NotificationLevel::Info,
            );
            super::COMPOSITOR.lock().mark_scene_dirty();
            return true;
        }
        Some(crate::kernel::desktop_services::DesktopAction::Screenshot) => {
            drop(compositor);
            return take_screenshot();
        }
        _ => {}
    }
    if let Panel::Applications(mut launcher) = compositor.panel {
        match byte {
            27 => compositor.panel = Panel::Closed,
            b'\r' | b'\n' => {
                if let Some(id) = launcher.selected() {
                    compositor.pending_launch = Some(id);
                    compositor.panel = Panel::Closed;
                }
            }
            _ => {
                launcher.input(byte);
                compositor.panel = Panel::Applications(launcher);
            }
        }
        compositor.mark_scene_dirty();
        return true;
    }
    if byte == 27 {
        let target = match compositor.panel {
            Panel::DockWindows(_, _)
            | Panel::Overview
            | Panel::TaskManager
            | Panel::Notifications
            | Panel::Clipboard
            | Panel::QuickSettings
            | Panel::Detail(_)
            | Panel::AppError(_)
            | Panel::DockMenu(_, _) => Some(Panel::Closed),
            Panel::Power | Panel::PowerError(_) => Some(Panel::QuickSettings),
            _ => None,
        };
        if let Some(panel) = target {
            compositor.panel = panel;
            compositor.mark_scene_dirty();
            return true;
        }
    }
    if matches!(compositor.panel, Panel::Notifications) && matches!(byte, 8 | 127) {
        let mut notifications = [crate::kernel::desktop_services::Notification::EMPTY; 1];
        if crate::kernel::desktop_services::recent(&mut notifications) != 0 {
            crate::kernel::desktop_services::dismiss(notifications[0].id);
            compositor.mark_scene_dirty();
        }
        return true;
    }
    if compositor.panel != Panel::Closed {
        return false;
    }
    let Some(id) = compositor.focused_window_id else {
        return false;
    };
    let Some(window) = compositor.get_window_mut(id) else {
        return false;
    };
    if window.owner.is_none() || window.is_minimized {
        return false;
    }
    window.client_event([EVENT_KEY, u32::from(byte), 0, 0]);
    true
}

/// Captures the desktop without holding the compositor lock across the bitmap
/// encoding and filesystem write. Only the nearest-neighbour sampling of the
/// back buffer runs under the lock; the sampled preview is handed to
/// `screenshot::capture` outside it.
fn take_screenshot() -> bool {
    use crate::kernel::desktop_services::{notify, NotificationLevel};
    // Keep in sync with MAX_EDGE in kernel/screenshot.rs.
    const MAX_EDGE: usize = 200;
    let mut preview: alloc::vec::Vec<u32> = alloc::vec::Vec::new();
    if preview.try_reserve_exact(MAX_EDGE * MAX_EDGE).is_err() {
        let _ = notify(
            "Screenshot failed",
            "Not enough memory for screenshot",
            NotificationLevel::Error,
        );
        return true;
    }
    preview.resize(MAX_EDGE * MAX_EDGE, 0);
    let size = {
        let compositor = super::COMPOSITOR.lock();
        let surface = &compositor.back_buffer;
        if !surface.is_valid() || surface.width == 0 || surface.height == 0 {
            None
        } else {
            let (width, height) = if surface.width >= surface.height {
                (MAX_EDGE, (surface.height * MAX_EDGE / surface.width).max(1))
            } else {
                ((surface.width * MAX_EDGE / surface.height).max(1), MAX_EDGE)
            };
            // capture() flips rows while encoding, so pre-flip here: the
            // second pass over the preview (same dimensions) then reproduces
            // the identical bitmap.
            for row in 0..height {
                let source_y =
                    surface.height - 1 - (height - 1 - row) * surface.height / height;
                for col in 0..width {
                    let source_x = col * surface.width / width;
                    preview[row * MAX_EDGE + col] = surface.get_pixel(source_x, source_y);
                }
            }
            Some((width, height))
        }
    };
    let mut path = [0; 96];
    let result = match size {
        Some((width, height)) => {
            // The preview outlives this read-only surface; capture only reads.
            let preview_surface = super::surface::Surface::from_raw(
                width,
                height,
                MAX_EDGE,
                preview.as_mut_ptr(),
            );
            crate::kernel::screenshot::capture(&preview_surface, &mut path)
        }
        None => Err("No desktop frame is available"),
    };
    match result {
        Ok(length) => {
            if let Ok(path) = core::str::from_utf8(&path[..length]) {
                let _ = notify("Screenshot saved", path, NotificationLevel::Success);
            }
        }
        Err(error) => {
            let _ = notify("Screenshot failed", error, NotificationLevel::Error);
        }
    }
    super::COMPOSITOR.lock().mark_scene_dirty();
    true
}

fn owned_window(
    engine: &mut CompositorEngine,
    owner: u32,
    handle: u64,
) -> Result<&mut Window, i64> {
    let id = usize::try_from(handle).map_err(|_| -posix::EBADF)?;
    engine
        .get_window_mut(id)
        .filter(|window| window.owner == Some(owner))
        .ok_or(-posix::EBADF)
}

pub fn create(
    owner: u32,
    app_id: crate::kernel::app_runtime::AppId,
    name: u64,
    width: u64,
    height: u64,
) -> Result<i64, i64> {
    // U-03: no window creation (hence no focus acquisition) while locked.
    if crate::kernel::desktop_lock::is_locked() {
        return Err(-posix::EPERM);
    }
    let mut title = [0; 64];
    let size = uaccess::copy_str_from_user(name, &mut title)?;
    let title = core::str::from_utf8(&title[..size]).map_err(|_| -posix::EINVAL)?;
    if title.is_empty() || title.chars().any(char::is_control) {
        return Err(-posix::EINVAL);
    }
    let width = usize::try_from(width).map_err(|_| -posix::EINVAL)?;
    let height = usize::try_from(height).map_err(|_| -posix::EINVAL)?;
    let mut engine = super::COMPOSITOR.lock();
    let id = engine
        .create_client_window(Some(owner), title, width, height, false)
        .ok_or(-posix::ENOSPC)?;
    if let Some(window) = engine.get_window_mut(id) {
        window.app_id = Some(app_id);
    }
    engine.mark_scene_dirty();
    Ok(id as i64)
}

pub fn close(owner: u32, handle: u64) -> Result<i64, i64> {
    let mut engine = super::COMPOSITOR.lock();
    let id = owned_window(&mut engine, owner, handle)?.id;
    engine.close_window(id);
    Ok(0)
}

pub fn poll(owner: u32, handle: u64, destination: u64) -> Result<i64, i64> {
    // U-03: nothing is deliverable while locked (queues are also
    // flushed at lock time; events queued later stay gated here).
    if crate::kernel::desktop_lock::is_locked() {
        return Err(-posix::EAGAIN);
    }
    uaccess::validate_user_range(destination, 16, true)?;
    let bytes = {
        let mut engine = super::COMPOSITOR.lock();
        let window = owned_window(&mut engine, owner, handle)?;
        let Some(event) = window.events.pop() else {
            return Ok(0);
        };
        let mut bytes = [0; 16];
        for (word, slot) in event.into_iter().zip(bytes.chunks_exact_mut(4)) {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        bytes
    };
    uaccess::copy_to_user(&bytes, destination)?;
    Ok(1)
}

pub fn present(owner: u32, handle: u64, source: u64, length: u64) -> Result<i64, i64> {
    if !task::native_alive(owner) {
        return Err(-posix::ESRCH);
    }
    // Snapshot the surface geometry under the compositor lock, but copy the
    // user frame outside it: a frame can be up to 16 MiB, and the copy must
    // not run with interrupts disabled (or nest VMM_LOCK inside COMPOSITOR).
    let count = {
        let mut engine = super::COMPOSITOR.lock();
        let window = owned_window(&mut engine, owner, handle)?;
        let surface = &window.surface;
        if !surface.is_valid() || surface.stride != surface.width {
            return Err(-posix::EFAULT);
        }
        // Frames are tightly packed. Opaque windows use XRGB8888; glass windows use ARGB8888.
        let count = surface
            .width
            .checked_mul(surface.height)
            .and_then(|p| p.checked_mul(4))
            .ok_or(-posix::EINVAL)?;
        if length != count as u64 {
            return Err(-posix::EINVAL);
        }
        count
    };
    uaccess::validate_user_range(source, count, false)?;
    // Copy in 64 KiB chunks so large tiled/fullscreen windows (4-8 MiB) never
    // fail with -ENOMEM on the kernel heap during present().
    const CHUNK_BYTES: usize = 64 * 1024;
    let mut chunk: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    chunk
        .try_reserve_exact(CHUNK_BYTES.min(count))
        .map_err(|_| -posix::ENOMEM)?;
    chunk.resize(CHUNK_BYTES.min(count), 0);

    let mut offset = 0usize;
    let mut win_id = 0usize;
    while offset < count {
        let len = (count - offset).min(chunk.len());
        uaccess::copy_from_user(source + offset as u64, &mut chunk[..len])?;
        let mut engine = super::COMPOSITOR.lock();
        let window = owned_window(&mut engine, owner, handle)?;
        let surface = &mut window.surface;
        if !surface.is_valid() || surface.stride != surface.width {
            return Err(-posix::EFAULT);
        }
        let current = surface
            .width
            .checked_mul(surface.height)
            .and_then(|p| p.checked_mul(4))
            .ok_or(-posix::EINVAL)?;
        if current != count {
            return Err(-posix::EINVAL);
        }
        let destination =
            unsafe { core::slice::from_raw_parts_mut(surface.pixels.cast::<u8>(), count) };
        destination[offset..offset + len].copy_from_slice(&chunk[..len]);
        win_id = window.id;
        offset += len;
    }
    let mut engine = super::COMPOSITOR.lock();
    let _ = owned_window(&mut engine, owner, handle)?;
    engine.mark_client_dirty(win_id);
    Ok(0)
}

pub fn size(owner: u32, handle: u64) -> Result<i64, i64> {
    let mut engine = super::COMPOSITOR.lock();
    let window = owned_window(&mut engine, owner, handle)?;
    Ok(((window.surface.width as u64) << 32 | window.surface.height as u64) as i64)
}

/// Enable live acrylic composition for an owned native window. Glass clients
/// submit ARGB8888 pixels; zero alpha reveals the blurred, tinted scene below.
pub fn set_glass(owner: u32, handle: u64, enabled: u64) -> Result<i64, i64> {
    if enabled > 1 {
        return Err(-posix::EINVAL);
    }
    let mut engine = super::COMPOSITOR.lock();
    let window = owned_window(&mut engine, owner, handle)?;
    window.is_glass = enabled != 0;
    if enabled != 0 {
        window.surface.clear(0);
    }
    let win_id = window.id;
    engine.mark_client_dirty(win_id);
    Ok(0)
}

pub fn export_menus(owner: u32, window: u64, spec_ptr: u64, spec_len: u64) -> Result<i64, i64> {
    let wid = window as usize;
    {
        let engine = super::COMPOSITOR.lock();
        let owns = engine
            .windows
            .iter()
            .flatten()
            .any(|w| w.id == wid && w.owner == Some(owner));
        if !owns {
            return Err(-posix::EPERM);
        }
    }
    if spec_len == 0 {
        crate::ui::bar::clear_window_menus(wid);
        super::COMPOSITOR.lock().scene_dirty = true;
        return Ok(0);
    }
    if spec_len > 4096 {
        return Err(-posix::EINVAL);
    }
    let mut buf = alloc::vec![0u8; spec_len as usize];
    uaccess::copy_from_user(spec_ptr, &mut buf)?;
    let spec = core::str::from_utf8(&buf).map_err(|_| -posix::EINVAL)?;
    crate::ui::bar::export_window_menus_spec(wid, spec);
    super::COMPOSITOR.lock().scene_dirty = true;
    Ok(0)
}
