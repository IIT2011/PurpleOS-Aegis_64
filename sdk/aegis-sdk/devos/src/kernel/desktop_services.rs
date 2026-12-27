//! Bounded shared service foundations for the shell and native applications.
//!
//! These stores avoid heap allocation so kernel notifications and clipboard
//! access remain predictable on small-memory machines.

use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopAction {
    Launcher,
    NextWindow,
    PreviousWindow,
    Overview,
    QuickSettings,
    ToggleFocusMode,
    SettingsSearch,
    ShowNotifications,
    ClipboardHistory,
    Screenshot,
    SystemMonitor,
    FileSearch,
    LockSession,
    TileWindows,
    CascadeWindows,
    ShowDesktop,
    SnapLeft,
    SnapRight,
    ToggleMaximize,
}

#[derive(Clone, Copy)]
pub struct ShortcutBinding {
    pub action: DesktopAction,
    pub key: u8,
    pub modifiers: u8,
}

const MOD_CTRL: u8 = crate::drivers::keyboard::KBD_MOD_CTRL;
const MOD_ALT: u8 = crate::drivers::keyboard::KBD_MOD_ALT;
const MOD_SHIFT: u8 = crate::drivers::keyboard::KBD_MOD_SHIFT;

/// Built-in actions share one binding table so the shortcut editor can later
/// replace defaults without adding feature-specific keyboard branches.
pub const DEFAULT_SHORTCUTS: [ShortcutBinding; 16] = [
    ShortcutBinding {
        action: DesktopAction::Launcher,
        key: b' ',
        modifiers: MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::NextWindow,
        key: b'\t',
        modifiers: MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::PreviousWindow,
        key: b'\t',
        modifiers: MOD_ALT | MOD_SHIFT,
    },
    ShortcutBinding {
        action: DesktopAction::Overview,
        key: b'o',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::ShowNotifications,
        key: b'n',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::ClipboardHistory,
        key: b'v',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::ToggleFocusMode,
        key: b'f',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::Screenshot,
        key: b's',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::LockSession,
        key: b'l',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::QuickSettings,
        key: b'q',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::TileWindows,
        key: b't',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::CascadeWindows,
        key: b'c',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::ShowDesktop,
        key: b'd',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::SnapLeft,
        key: b'h',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::SnapRight,
        key: b'j',
        modifiers: MOD_CTRL | MOD_ALT,
    },
    ShortcutBinding {
        action: DesktopAction::ToggleMaximize,
        key: b'm',
        modifiers: MOD_CTRL | MOD_ALT,
    },
];

static FOCUS_MODE: AtomicBool = AtomicBool::new(false);

pub fn focus_mode_enabled() -> bool {
    FOCUS_MODE.load(Ordering::Acquire)
}

pub fn toggle_focus_mode() -> bool {
    !FOCUS_MODE.fetch_xor(true, Ordering::AcqRel)
}

pub fn resolve_shortcut(key: u8, modifiers: u8) -> Option<DesktopAction> {
    let relevant = modifiers & (MOD_CTRL | MOD_ALT | MOD_SHIFT);
    let normalized_key = if (relevant & MOD_CTRL) != 0 && (1..=26).contains(&key) {
        b'a' + (key - 1)
    } else {
        key.to_ascii_lowercase()
    };
    let mut launcher_key = [0; 1];
    let launcher_key =
        crate::kernel::preferences::get(b"desktop.shortcut.launcher", &mut launcher_key)
            .ok()
            .flatten()
            .filter(|length| *length == 1)
            .map(|_| launcher_key[0])
            .unwrap_or(b' ');
    DEFAULT_SHORTCUTS
        .iter()
        .find(|binding| {
            let binding_key = configured_key(binding, launcher_key).to_ascii_lowercase();
            binding_key == normalized_key && binding.modifiers == relevant
        })
        .map(|binding| binding.action)
}

fn configured_key(binding: &ShortcutBinding, launcher_key: u8) -> u8 {
    if binding.action == DesktopAction::Launcher {
        return launcher_key;
    }
    let name: &[u8] = match binding.action {
        DesktopAction::NextWindow => b"desktop.hk.next",
        DesktopAction::PreviousWindow => b"desktop.hk.prev",
        DesktopAction::Overview => b"desktop.hk.overview",
        DesktopAction::ShowNotifications => b"desktop.hk.notify",
        DesktopAction::ClipboardHistory => b"desktop.hk.clipboard",
        DesktopAction::ToggleFocusMode => b"desktop.hk.focus",
        DesktopAction::Screenshot => b"desktop.hk.screenshot",
        DesktopAction::LockSession => b"desktop.hk.lock",
        _ => return binding.key,
    };
    let mut value = [0];
    crate::kernel::preferences::get(name, &mut value)
        .ok()
        .flatten()
        .filter(|length| *length == 1 && (0x20..=0x7e).contains(&value[0]))
        .map_or(binding.key, |_| value[0])
}

pub const NOTIFICATION_CAPACITY: usize = 16;
pub const CLIPBOARD_CAPACITY: usize = 8;
const TITLE_BYTES: usize = 40;
const BODY_BYTES: usize = 112;
const CLIPBOARD_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Copy)]
pub struct Notification {
    pub id: u32,
    pub tick: u64,
    pub level: NotificationLevel,
    pub unread: bool,
    title: [u8; TITLE_BYTES],
    title_len: usize,
    body: [u8; BODY_BYTES],
    body_len: usize,
}

impl Notification {
    pub const EMPTY: Self = Self {
        id: 0,
        tick: 0,
        level: NotificationLevel::Info,
        unread: false,
        title: [0; TITLE_BYTES],
        title_len: 0,
        body: [0; BODY_BYTES],
        body_len: 0,
    };

    pub fn title(&self) -> &str {
        core::str::from_utf8(&self.title[..self.title_len]).unwrap_or("")
    }

    pub fn body(&self) -> &str {
        core::str::from_utf8(&self.body[..self.body_len]).unwrap_or("")
    }
}

struct NotificationQueue {
    entries: [Notification; NOTIFICATION_CAPACITY],
    next_id: u32,
    len: usize,
}

impl NotificationQueue {
    const EMPTY: Self = Self {
        entries: [Notification::EMPTY; NOTIFICATION_CAPACITY],
        next_id: 1,
        len: 0,
    };
}

static NOTIFICATIONS: Spinlock<NotificationQueue> = Spinlock::new(NotificationQueue::EMPTY);

fn copy_utf8(output: &mut [u8], input: &str) -> usize {
    let mut length = input.len().min(output.len());
    while !input.is_char_boundary(length) {
        length -= 1;
    }
    output[..length].copy_from_slice(&input.as_bytes()[..length]);
    length
}

/// Add a notification and return its stable ID for dismissal or marking read.
pub fn notify(title: &str, body: &str, level: NotificationLevel) -> Option<u32> {
    if title.is_empty() || title.len() > 512 || body.len() > 2048 {
        return None;
    }
    let mut queue = NOTIFICATIONS.lock();
    let id = queue.next_id;
    queue.next_id = queue.next_id.wrapping_add(1).max(1);
    let mut item = Notification::EMPTY;
    item.id = id;
    item.tick = crate::drivers::pit::get_ticks();
    item.level = level;
    item.unread = true;
    item.title_len = copy_utf8(&mut item.title, title);
    item.body_len = copy_utf8(&mut item.body, body);
    if queue.len == NOTIFICATION_CAPACITY {
        queue.entries.copy_within(1..NOTIFICATION_CAPACITY, 0);
        queue.entries[NOTIFICATION_CAPACITY - 1] = item;
    } else {
        let index = queue.len;
        queue.entries[index] = item;
        queue.len = index + 1;
    }
    Some(id)
}

/// Return recent notifications newest-first in a caller-owned fixed buffer.
pub fn recent(output: &mut [Notification]) -> usize {
    let queue = NOTIFICATIONS.lock();
    let focus_mode = focus_mode_enabled();
    let mut count = 0;
    for item in queue.entries[..queue.len].iter().rev() {
        if focus_mode && matches!(item.level, NotificationLevel::Info | NotificationLevel::Success) {
            continue;
        }
        if count == output.len() { break; }
        output[count] = *item;
        count += 1;
    }
    count
}

pub fn mark_read(id: u32) -> bool {
    let mut queue = NOTIFICATIONS.lock();
    let len = queue.len;
    let Some(item) = queue.entries[..len].iter_mut().find(|item| item.id == id) else {
        return false;
    };
    item.unread = false;
    true
}

pub fn dismiss(id: u32) -> bool {
    let mut queue = NOTIFICATIONS.lock();
    let Some(index) = queue.entries[..queue.len]
        .iter()
        .position(|item| item.id == id)
    else {
        return false;
    };
    let old_len = queue.len;
    for slot in index..old_len - 1 {
        queue.entries[slot] = queue.entries[slot + 1];
    }
    queue.len = old_len - 1;
    queue.entries[old_len - 1] = Notification::EMPTY;
    true
}

pub fn unread_count() -> usize {
    NOTIFICATIONS
        .lock()
        .entries
        .iter()
        .filter(|item| item.id != 0 && item.unread)
        .count()
}

/// Returns the newest active notification toast (within 4 seconds) if not
/// suppressed by Focus Mode or Gaming Mode.
pub fn latest_toast(now_ticks: u64) -> Option<Notification> {
    let queue = NOTIFICATIONS.lock();
    let suppress_routine = focus_mode_enabled() || crate::kernel::gaming::is_active();
    for item in queue.entries[..queue.len].iter().rev() {
        if item.id == 0 || !item.unread || now_ticks.saturating_sub(item.tick) >= 400 {
            continue;
        }
        if suppress_routine
            && matches!(item.level, NotificationLevel::Info | NotificationLevel::Success)
        {
            continue;
        }
        return Some(*item);
    }
    None
}

#[derive(Clone, Copy)]
pub struct ClipboardItem {
    bytes: [u8; CLIPBOARD_BYTES],
    len: usize,
    pub tick: u64,
}

impl ClipboardItem {
    const EMPTY: Self = Self {
        bytes: [0; CLIPBOARD_BYTES],
        len: 0,
        tick: 0,
    };

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

struct Clipboard {
    entries: [ClipboardItem; CLIPBOARD_CAPACITY],
    next: usize,
    len: usize,
}

impl Clipboard {
    const EMPTY: Self = Self {
        entries: [ClipboardItem::EMPTY; CLIPBOARD_CAPACITY],
        next: 0,
        len: 0,
    };
}

static CLIPBOARD: Spinlock<Clipboard> = Spinlock::new(Clipboard::EMPTY);

/// Save a clipboard value unless it is marked private. Newest-first indexing is
/// used by the clipboard history UI; duplicate consecutive values are coalesced.
pub fn clipboard_push(text: &str, private: bool) -> bool {
    if private || text.is_empty() || text.len() > 16 * 1024 {
        return false;
    }
    let mut clipboard = CLIPBOARD.lock();
    let previous = (clipboard.next + CLIPBOARD_CAPACITY - 1) % CLIPBOARD_CAPACITY;
    if clipboard.len > 0 && clipboard.entries[previous].as_str() == text {
        return true;
    }
    let mut item = ClipboardItem::EMPTY;
    item.len = copy_utf8(&mut item.bytes, text);
    if item.len == 0 {
        return false;
    }
    item.tick = crate::drivers::pit::get_ticks();
    let index = clipboard.next;
    clipboard.entries[index] = item;
    clipboard.next = (index + 1) % CLIPBOARD_CAPACITY;
    clipboard.len = (clipboard.len + 1).min(CLIPBOARD_CAPACITY);
    true
}

pub fn clipboard_get(newest_index: usize) -> Option<ClipboardItem> {
    let clipboard = CLIPBOARD.lock();
    if newest_index >= clipboard.len {
        return None;
    }
    let index = (clipboard.next + CLIPBOARD_CAPACITY - 1 - newest_index) % CLIPBOARD_CAPACITY;
    Some(clipboard.entries[index])
}

pub fn clipboard_clear() {
    *CLIPBOARD.lock() = Clipboard::EMPTY;
}

pub fn reset_user_session() {
    *NOTIFICATIONS.lock() = NotificationQueue::EMPTY;
    *CLIPBOARD.lock() = Clipboard::EMPTY;
    FOCUS_MODE.store(false, Ordering::Release);
}

/// Typed clipboard categories separating plain text, generic files,
/// documents, images, and audio/video media.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClipboardKind {
    Text = 0,
    File = 1,
    Document = 2,
    Image = 3,
    Media = 4,
}

impl ClipboardKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Text),
            1 => Some(Self::File),
            2 => Some(Self::Document),
            3 => Some(Self::Image),
            4 => Some(Self::Media),
            _ => None,
        }
    }

    /// Classify a copied path or raw binary payload into Image, Media, Document, File, or Text.
    pub fn classify(payload: &[u8]) -> Self {
        // Binary magic-byte detection for Images
        if payload.len() >= 4
            && (&payload[..4] == b"\x89PNG"
                || &payload[..2] == b"BM"
                || &payload[..3] == b"\xFF\xD8\xFF"
                || &payload[..4] == b"GIF8"
                || &payload[..4] == b"qoif"
                || &payload[..4] == b"ARGB"
                || (payload.len() >= 12 && &payload[..4] == b"RIFF" && &payload[8..12] == b"WEBP"))
        {
            return Self::Image;
        }
        // Binary magic-byte detection for Audio/Video Media
        if payload.len() >= 4
            && (&payload[..4] == b"fLaC"
                || &payload[..4] == b"OggS"
                || &payload[..3] == b"ID3"
                || &payload[..4] == b"\x1A\x45\xDF\xA3"
                || (payload.len() >= 12 && &payload[..4] == b"RIFF" && (&payload[8..12] == b"WAVE" || &payload[8..12] == b"AVI "))
                || (payload.len() >= 8 && &payload[4..8] == b"ftyp"))
        {
            return Self::Media;
        }
        // Binary magic-byte detection for PDF Document
        if payload.len() >= 5 && &payload[..5] == b"%PDF-" {
            return Self::Document;
        }

        if let Ok(s) = core::str::from_utf8(payload) {
            let t = s.trim();
            if t.starts_with('/') && !t.contains('\n') && t.len() <= 256 {
                let ext = t.rsplit('.').next().unwrap_or("");
                if is_image_ext(ext) {
                    return Self::Image;
                }
                if is_media_ext(ext) {
                    return Self::Media;
                }
                if is_document_ext(ext) {
                    return Self::Document;
                }
                return Self::File;
            }
        }
        Self::Text
    }
}

fn eq_any_ci(ext: &str, list: &[&str]) -> bool {
    list.iter().any(|&c| ext.eq_ignore_ascii_case(c))
}

pub fn is_image_ext(ext: &str) -> bool {
    eq_any_ci(
        ext,
        &[
            // Raster & Web
            "png", "jpg", "jpeg", "webp", "avif", "gif", "heic", "heif",
            "bmp", "tif", "tiff", "ppm", "pgm", "pbm", "tga", "ico", "cur", "qoi", "jxl",
            // Camera RAW
            "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2",
            // Layered / Design
            "psd", "xcf", "kra", "afphoto",
            // Vector
            "svg", "svgz", "eps", "ai", "cdr", "wmf", "emf",
        ],
    )
}

pub fn is_media_ext(ext: &str) -> bool {
    eq_any_ci(
        ext,
        &[
            // Audio
            "mp3", "aac", "m4a", "ogg", "oga", "opus", "wma",
            "wav", "flac", "alac", "aiff", "aif", "pcm", "ape", "wv",
            "mid", "midi", "mod", "xm", "it", "s3m",
            // Video
            "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "flv", "ts", "m2ts", "3gp", "ogv",
            "h264", "264", "h265", "hevc", "ivf", "y4m", "mpeg", "mpg",
            // Subtitles & Playlists
            "srt", "vtt", "ass", "ssa", "sub", "m3u", "m3u8", "pls", "xspf",
        ],
    )
}

pub fn is_document_ext(ext: &str) -> bool {
    eq_any_ci(
        ext,
        &[
            // Fixed-Layout & Publishing
            "pdf", "ps", "xps", "djvu", "epub", "mobi", "azw3", "fb2",
            // Word Processing & Rich Text
            "docx", "odt", "rtf", "pages", "doc", "wps", "wpd",
            // Spreadsheets & Tabular
            "xlsx", "xls", "ods", "csv", "tsv", "numbers", "parquet",
            // Presentations
            "pptx", "ppt", "odp", "key",
            // Plain Text, Notes & Markup
            "txt", "md", "markdown", "rst", "adoc", "org", "tex", "latex", "log", "nfo",
            // Structured Data & Configs
            "json", "jsonl", "yaml", "yml", "toml", "xml", "ini", "cfg", "conf", "env", "sql",
            // Source Code & Scripts
            "rs", "c", "h", "cpp", "cc", "hpp", "s", "asm", "zig", "go",
            "html", "htm", "css", "js", "mjs", "ts", "tsx", "py", "sh", "bash", "java", "kt", "rb", "php", "lua",
        ],
    )
}

struct TypedClipboardStore {
    slots: [alloc::vec::Vec<u8>; 5],
    latest: ClipboardKind,
}

impl TypedClipboardStore {
    const fn new() -> Self {
        Self {
            slots: [
                alloc::vec::Vec::new(),
                alloc::vec::Vec::new(),
                alloc::vec::Vec::new(),
                alloc::vec::Vec::new(),
                alloc::vec::Vec::new(),
            ],
            latest: ClipboardKind::Text,
        }
    }
}

static TYPED_CLIPBOARD: crate::sync::Spinlock<TypedClipboardStore> =
    crate::sync::Spinlock::new(TypedClipboardStore::new());

/// Push a typed payload (<= 64 KiB) into its dedicated category slot.
/// Pass `kind = None` (0xFF) to auto-classify into Text / File / Document / Image / Media.
pub fn clipboard_push_typed(kind: Option<ClipboardKind>, data: &[u8]) -> ClipboardKind {
    let resolved = kind.unwrap_or_else(|| ClipboardKind::classify(data));
    let mut store = TYPED_CLIPBOARD.lock();
    let cap = data.len().min(65536);
    store.slots[resolved as usize].clear();
    store.slots[resolved as usize].extend_from_slice(&data[..cap]);
    store.latest = resolved;
    resolved
}

/// Retrieve the latest payload for a specific category (`Some(kind)`),
/// or the most recently copied category (`None`).
pub fn clipboard_get_typed(kind: Option<ClipboardKind>) -> (ClipboardKind, alloc::vec::Vec<u8>) {
    let store = TYPED_CLIPBOARD.lock();
    let k = kind.unwrap_or(store.latest);
    (k, store.slots[k as usize].clone())
}

/// Return `(bitmask_of_non_empty_categories, latest_kind_u8)`.
pub fn clipboard_kinds_mask() -> (u8, u8) {
    let store = TYPED_CLIPBOARD.lock();
    let mut mask = 0u8;
    for i in 0..5 {
        if !store.slots[i].is_empty() {
            mask |= 1 << i;
        }
    }
    (mask, store.latest as u8)
}

static VIEWER_OPEN_PATH: crate::sync::Spinlock<alloc::string::String> =
    crate::sync::Spinlock::new(alloc::string::String::new());

pub fn set_viewer_open_path(path: &str) {
    let mut p = VIEWER_OPEN_PATH.lock();
    p.clear();
    p.push_str(&path[..path.len().min(256)]);
}

pub fn take_viewer_open_path() -> alloc::string::String {
    let mut p = VIEWER_OPEN_PATH.lock();
    let out = p.clone();
    p.clear();
    out
}
