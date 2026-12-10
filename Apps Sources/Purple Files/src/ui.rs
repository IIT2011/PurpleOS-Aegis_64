//! Purple Files UI state, layout, hit-testing, system protection guards, and Live Aero ARGB8888 renderer.

use crate::abi::{install_application, remove_application, BTN_LEFT, BTN_RIGHT};
use crate::font;
use crate::ops::{
    collect_simplified_selection, duplicate_item, is_self_or_descendant, supports_dropping,
    trash_item, unique_dest_path, validate_rename, ClipItem, ClipOp, ClipboardBatch, UndoKind,
    UndoManager, UndoRecord, MAX_CLIP_ITEMS,
};
use crate::fs;
use crate::fs::{
    classify_zone, contains_ci, copy_item, create_file, delete_item, join_path, launch_app,
    list_dir, mkdir, parent_path, query_root_rw, read_preview, rename_or_move, write_file,
    EntryKind, FileEntry, StackStr, ZonePolicy, MAX_ENTRIES, MAX_PATH,
};
use crate::gfx::{
    argb, draw_arrow_down, draw_arrow_left, draw_arrow_right, draw_arrow_up, draw_file_icon,
    draw_folder_icon, draw_grid_glyph, draw_line_h, draw_line_v, draw_list_glyph, draw_lock_glyph,
    draw_mac_window_buttons_right, draw_purple_files_logo, draw_refresh_glyph, draw_shield_glyph,
    fill_rect, fill_rounded_rect, fill_rounded_rect_raw, fill_rounded_rect_vgrad, rgb,
    stroke_rounded_rect,
};

const TITLEBAR_H: i32 = 44;
const TOOLBAR_H: i32 = 42;
const BANNER_H: i32 = 26;
const STATUSBAR_H: i32 = 26;
const SIDEBAR_W: i32 = 192;
const INSPECTOR_W: i32 = 246;
const SCROLLBAR_W: i32 = 12;

// Palette — Deep Obsidian-Plum Live Aero Glass + Royal Amethyst Accents
const COL_BG_CANVAS: u32 = argb(0xEA, 0x16, 0x12, 0x24);
const COL_BG_SIDEBAR: u32 = argb(0xD6, 0x11, 0x0D, 0x1C);
const COL_BG_HEADER: u32 = argb(0xE2, 0x1B, 0x15, 0x2D);
const COL_BG_TOOLBAR: u32 = argb(0xDC, 0x17, 0x13, 0x27);
const COL_BG_STATUS: u32 = argb(0xE6, 0x12, 0x0E, 0x1E);
const COL_BG_SURFACE: u32 = argb(0xCC, 0x25, 0x1F, 0x3D);
const COL_BG_SURFACE_DIM: u32 = argb(0x70, 0x1B, 0x16, 0x2E);
const COL_BG_SURFACE_HOVER: u32 = argb(0xE0, 0x32, 0x29, 0x52);
const COL_BG_SELECTED: u32 = argb(0xEE, 0x6D, 0x28, 0xD9);
const COL_BORDER_SUBTLE: u32 = argb(0x40, 0xA7, 0x8B, 0xFA);
const COL_BORDER_ACCENT: u32 = argb(0xCC, 0xA8, 0x55, 0xF7);
const COL_TEXT_PRIMARY: u32 = rgb(0xF5, 0xF3, 0xFF);
const COL_TEXT_SECONDARY: u32 = rgb(0xB4, 0xA9, 0xD6);
const COL_TEXT_MUTED: u32 = rgb(0x7E, 0x73, 0xA1);
const COL_ACCENT: u32 = rgb(0x93, 0x33, 0xEA);
const COL_ACCENT_LIGHT: u32 = rgb(0xC0, 0x84, 0xFC);

const COL_PROTECT_AMBER: u32 = rgb(0xF5, 0x9E, 0x0B);
const COL_PROTECT_RED: u32 = rgb(0xFB, 0x71, 0x85);
const COL_WRITABLE_GREEN: u32 = rgb(0x34, 0xD3, 0x99);
const COL_KERNEL_CYAN: u32 = rgb(0x38, 0xBD, 0xF8);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Type,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusTarget {
    None,
    PathBar,
    SearchBar,
    ModalInput,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModalKind {
    None,
    NewFolder,
    NewFile,
    Rename,
    EditNote,
    MoveToNewFolder,
    ConfirmDelete,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Info,
    Ok,
    Warn,
    Err,
}

#[derive(Clone, Copy)]
struct SidebarPlace {
    label: &'static [u8],
    suffix: Option<&'static [u8]>,
    abs: Option<&'static [u8]>,
    protected: bool,
}

const PERSONAL_PLACES: [SidebarPlace; 7] = [
    SidebarPlace {
        label: b"Home",
        suffix: Some(b""),
        abs: None,
        protected: false,
    },
    SidebarPlace {
        label: b"Desktop",
        suffix: Some(b"/Desktop"),
        abs: None,
        protected: false,
    },
    SidebarPlace {
        label: b"Documents",
        suffix: Some(b"/Documents"),
        abs: None,
        protected: false,
    },
    SidebarPlace {
        label: b"Apps",
        suffix: Some(b"/Applications"),
        abs: None,
        protected: false,
    },
    SidebarPlace {
        label: b"Temp (/tmp)",
        suffix: None,
        abs: Some(b"/tmp"),
        protected: false,
    },
    SidebarPlace {
        label: b"System",
        suffix: None,
        abs: Some(b"/System"),
        protected: true,
    },
    SidebarPlace {
        label: b"Kernel (/proc)",
        suffix: None,
        abs: Some(b"/proc"),
        protected: true,
    },
];

pub struct AppState {
    pub width: i32,
    pub height: i32,
    pub should_exit: bool,
    pub dirty: bool,
    pub is_maximized: bool,

    // Navigation & policy
    pub home_dir: StackStr<MAX_PATH>,
    pub cwd: StackStr<MAX_PATH>,
    pub root_rw: bool,
    pub history: [StackStr<MAX_PATH>; 24],
    pub history_len: usize,
    pub history_idx: usize,

    // Directory entries & filtered view indices
    pub entries: [FileEntry; MAX_ENTRIES],
    pub entry_count: usize,
    pub view_indices: [usize; MAX_ENTRIES],
    pub view_count: usize,

    pub selected: Option<usize>,
    pub selected_multi: [bool; MAX_ENTRIES],
    pub hovered_item: Option<usize>,
    pub scroll_y: i32,
    pub view_mode: ViewMode,
    pub sort_by: SortBy,
    pub sort_asc: bool,
    pub show_inspector: bool,

    // Inputs
    focus: FocusTarget,
    path_input: StackStr<MAX_PATH>,
    search_input: StackStr<64>,

    // Clipboard & Undo (Dolphin-style multi-item & batch undo)
    clip: ClipboardBatch,
    undo: UndoManager,

    // Preview cache
    preview_path: StackStr<MAX_PATH>,
    preview_buf: [u8; 4096],
    preview_len: usize,

    // Modal & Context menu
    modal: ModalKind,
    modal_input: StackStr<180>,
    ctx_open: bool,
    ctx_x: i32,
    ctx_y: i32,

    // Pointer / Hover state
    mouse_x: i32,
    mouse_y: i32,
    prev_buttons: u32,
    hovered_win_btn: u8,
    tick: u64,
    last_click_idx: Option<usize>,
    last_click_tick: u64,
    drag_source: Option<usize>,
    drag_origin: (i32, i32),
    drag_moved: bool,

    // Status message
    status_msg: StackStr<96>,
    status_tone: StatusTone,
}

impl AppState {
    pub fn new(w: u32, h: u32) -> Self {
        let home_dir = fs::active_home();
        let mut cwd = fs::get_initial_cwd();
        if cwd.as_bytes() == b"/" {
            cwd = home_dir;
        }
        let root_rw = query_root_rw();
        let mut st = Self {
            width: w as i32,
            height: h as i32,
            should_exit: false,
            dirty: true,
            is_maximized: false,

            home_dir,
            cwd,
            root_rw,
            history: [StackStr::new(); 24],
            history_len: 1,
            history_idx: 0,

            entries: [FileEntry::empty(); MAX_ENTRIES],
            entry_count: 0,
            view_indices: [0; MAX_ENTRIES],
            view_count: 0,

            selected: None,
            selected_multi: [false; MAX_ENTRIES],
            hovered_item: None,
            scroll_y: 0,
            view_mode: ViewMode::Grid,
            sort_by: SortBy::Name,
            sort_asc: true,
            show_inspector: true,

            focus: FocusTarget::None,
            path_input: cwd,
            search_input: StackStr::new(),

            clip: ClipboardBatch::new(),
            undo: UndoManager::new(),

            preview_path: StackStr::new(),
            preview_buf: [0; 4096],
            preview_len: 0,

            modal: ModalKind::None,
            modal_input: StackStr::new(),
            ctx_open: false,
            ctx_x: 0,
            ctx_y: 0,

            mouse_x: 0,
            mouse_y: 0,
            prev_buttons: 0,
            hovered_win_btn: 0,
            tick: 0,
            last_click_idx: None,
            last_click_tick: 0,
            drag_source: None,
            drag_origin: (0, 0),
            drag_moved: false,

            status_msg: StackStr::from_bytes(b"Ready"),
            status_tone: StatusTone::Info,
        };
        st.history[0] = cwd;
        st.refresh();
        st
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.width = w as i32;
        self.height = h as i32;
        self.is_maximized = self.width >= 1000;
        self.ctx_open = false;
        self.clamp_scroll();
        self.dirty = true;
    }

    pub fn tick_idle(&mut self) {
        self.tick = self.tick.wrapping_add(1);
    }

    #[inline]
    fn zone(&self) -> ZonePolicy {
        classify_zone(self.cwd.as_bytes())
    }

    #[inline]
    fn has_banner(&self) -> bool {
        self.zone().is_read_only()
    }

    fn set_status(&mut self, msg: &[u8], tone: StatusTone) {
        self.status_msg.set(msg);
        self.status_tone = tone;
        self.dirty = true;
    }

    pub fn navigate_to(&mut self, path: &[u8]) {
        let mut norm = StackStr::<MAX_PATH>::new();
        fs::normalize_into(path, &mut norm);

        if norm.as_bytes() != self.cwd.as_bytes() {
            if self.history_idx + 1 < self.history_len {
                self.history_len = self.history_idx + 1;
            }
            if self.history_len < 24 {
                self.history[self.history_len] = norm;
                self.history_idx = self.history_len;
                self.history_len += 1;
            } else {
                for i in 1..24 {
                    self.history[i - 1] = self.history[i];
                }
                self.history[23] = norm;
                self.history_idx = 23;
            }
        }

        self.cwd = norm;
        self.path_input = norm;
        self.scroll_y = 0;
        self.clear_selection();
        self.search_input.clear();
        self.refresh();
        self.set_status(self.zone().banner_text(self.root_rw), StatusTone::Info);
    }

    pub fn go_back(&mut self) {
        if self.history_idx > 0 {
            self.history_idx -= 1;
            self.cwd = self.history[self.history_idx];
            self.path_input = self.cwd;
            self.scroll_y = 0;
            self.clear_selection();
            self.refresh();
        }
    }

    pub fn go_forward(&mut self) {
        if self.history_idx + 1 < self.history_len {
            self.history_idx += 1;
            self.cwd = self.history[self.history_idx];
            self.path_input = self.cwd;
            self.scroll_y = 0;
            self.clear_selection();
            self.refresh();
        }
    }

    pub fn go_up(&mut self) {
        if self.cwd.as_bytes() != b"/" {
            let p = parent_path(self.cwd.as_bytes());
            self.navigate_to(p.as_bytes());
        }
    }

    pub fn refresh(&mut self) {
        self.root_rw = query_root_rw();
        self.entry_count = list_dir(self.cwd.as_bytes(), &mut self.entries);
        self.preview_path.clear();
        self.rebuild_view();
        self.clamp_scroll();
        self.dirty = true;
    }

    fn rebuild_view(&mut self) {
        self.view_count = 0;
        let query = self.search_input.as_bytes();
        for i in 0..self.entry_count {
            if contains_ci(self.entries[i].name.as_bytes(), query) {
                self.view_indices[self.view_count] = i;
                self.view_count += 1;
            }
        }
        let n = self.view_count;
        for i in 0..n {
            for j in (i + 1)..n {
                let a = &self.entries[self.view_indices[i]];
                let b = &self.entries[self.view_indices[j]];
                if self.should_swap(a, b) {
                    self.view_indices.swap(i, j);
                }
            }
        }
        if let Some(sel) = self.selected {
            if sel >= self.view_count {
                self.selected = None;
            }
        }
        for vi in self.view_count..MAX_ENTRIES {
            self.selected_multi[vi] = false;
        }
        self.update_preview();
        self.clamp_scroll();
        self.dirty = true;
    }

    fn clear_selection(&mut self) {
        self.selected = None;
        self.selected_multi.fill(false);
    }

    fn select_single(&mut self, vi: usize) {
        self.selected = Some(vi);
        self.selected_multi.fill(false);
        if vi < MAX_ENTRIES {
            self.selected_multi[vi] = true;
        }
    }

    fn toggle_select(&mut self, vi: usize) {
        if vi >= self.view_count {
            return;
        }
        self.selected_multi[vi] = !self.selected_multi[vi];
        if self.selected_multi[vi] {
            self.selected = Some(vi);
        } else if self.selected == Some(vi) {
            self.selected = (0..self.view_count).find(|&i| self.selected_multi[i]);
        }
    }

    fn select_all(&mut self) {
        if self.view_count == 0 {
            return;
        }
        for vi in 0..self.view_count {
            self.selected_multi[vi] = true;
        }
        if self.selected.is_none() {
            self.selected = Some(0);
        }
        self.update_preview();
        self.dirty = true;
    }

    fn selected_count(&self) -> usize {
        (0..self.view_count)
            .filter(|&vi| self.selected_multi[vi])
            .count()
    }

    fn is_view_selected(&self, vi: usize) -> bool {
        (vi < self.view_count && self.selected_multi[vi]) || self.selected == Some(vi)
    }

    fn select_by_names(&mut self, names: &[StackStr<64>], count: usize) {
        self.clear_selection();
        let mut first = None;
        for vi in 0..self.view_count {
            let ent_name = self.entries[self.view_indices[vi]].name.as_bytes();
            if names[..count].iter().any(|n| n.as_bytes() == ent_name) {
                self.selected_multi[vi] = true;
                if first.is_none() {
                    first = Some(vi);
                }
            }
        }
        self.selected = first;
        self.ensure_selected_visible();
        self.update_preview();
    }

    fn select_next_after_remove(&mut self, old_index: usize) {
        self.clear_selection();
        if self.view_count == 0 {
            return;
        }
        let next = old_index.min(self.view_count - 1);
        self.select_single(next);
        self.ensure_selected_visible();
        self.update_preview();
    }

    fn should_swap(&self, a: &FileEntry, b: &FileEntry) -> bool {
        if a.is_dir != b.is_dir {
            return !a.is_dir && b.is_dir;
        }
        let ord = match self.sort_by {
            SortBy::Name => cmp_ci(a.name.as_bytes(), b.name.as_bytes()),
            SortBy::Size => a.size_bytes.cmp(&b.size_bytes),
            SortBy::Type => cmp_ci(a.type_label(), b.type_label()),
        };
        if self.sort_asc {
            ord == core::cmp::Ordering::Greater
        } else {
            ord == core::cmp::Ordering::Less
        }
    }

    fn selected_entry(&self) -> Option<&FileEntry> {
        self.selected
            .and_then(|vi| self.view_indices.get(vi).copied())
            .map(|idx| &self.entries[idx])
    }

    fn selected_is_protected(&self) -> bool {
        self.selected_entry()
            .is_none_or(|ent| ent.is_protected || self.zone().is_read_only())
    }

    fn selected_is_user_app(&self) -> bool {
        self.cwd.as_bytes().ends_with(b"/Applications")
            && self.selected_entry().is_some_and(|entry| {
                !entry.is_dir && entry.ext_bytes().eq_ignore_ascii_case(b"apapplication")
            })
    }

    fn selected_is_editable_text(&self) -> bool {
        if let Some(ent) = self.selected_entry() {
            !ent.is_dir
                && !ent.is_protected
                && self.zone().allows_file_write(self.root_rw)
                && ent.is_text_previewable()
        } else {
            false
        }
    }

    fn update_preview(&mut self) {
        if !self.show_inspector {
            return;
        }
        if let Some(ent) = self.selected_entry().copied() {
            if ent.is_dir {
                self.preview_path.clear();
                self.preview_len = 0;
                return;
            }
            let full = join_path(self.cwd.as_bytes(), ent.name.as_bytes());
            if full.as_bytes() != self.preview_path.as_bytes() {
                self.preview_path = full;
                if ent.is_text_previewable() {
                    self.preview_len = read_preview(full.as_bytes(), &mut self.preview_buf);
                } else {
                    self.preview_len = 0;
                }
            }
        } else {
            self.preview_path.clear();
            self.preview_len = 0;
        }
    }

    fn open_selected(&mut self) {
        if let Some(ent) = self.selected_entry().copied() {
            if ent.is_dir {
                let next = join_path(self.cwd.as_bytes(), ent.name.as_bytes());
                self.navigate_to(next.as_bytes());
            } else if ent.kind == EntryKind::App && self.cwd.as_bytes() == b"/System/Applications" {
                match launch_app(ent.name.as_bytes()) {
                    Ok(()) => self.set_status(b"Launched verified Purple App", StatusTone::Ok),
                    Err(e) => self.set_status(e.as_bytes(), StatusTone::Err),
                }
            } else {
                self.show_inspector = true;
                self.update_preview();
                if ent.is_text_previewable() {
                    self.set_status(b"Preview opened in Inspector", StatusTone::Info);
                } else {
                    self.set_status(b"Binary/system asset inspected (execution outside /System/Applications blocked)", StatusTone::Warn);
                }
            }
        }
    }

    fn do_copy(&mut self, cut: bool) {
        let mut items = [ClipItem::empty(); MAX_CLIP_ITEMS];
        let count = collect_simplified_selection(
            self.cwd.as_bytes(),
            &self.entries,
            &self.view_indices,
            self.view_count,
            &self.selected_multi,
            &mut items,
        );
        if count == 0 {
            if let Some(ent) = self.selected_entry().copied() {
                items[0] = ClipItem {
                    path: join_path(self.cwd.as_bytes(), ent.name.as_bytes()),
                    name: ent.name,
                    is_dir: ent.is_dir,
                };
            } else {
                return;
            }
        }
        let actual_count = if count == 0 { 1 } else { count };
        for i in 0..actual_count {
            let item = &items[i];
            if cut
                && (fs::is_entry_protected(self.cwd.as_bytes(), item.name.as_bytes())
                    || (self.cwd.as_bytes().ends_with(b"/Applications")
                        && item.name.as_bytes().windows(14).any(|w| w.eq_ignore_ascii_case(b".apapplication")))
                    || !self.zone().allows_file_write(self.root_rw))
            {
                self.set_status(
                    b"AegisDetect: Cannot cut protected or read-only system files",
                    StatusTone::Warn,
                );
                return;
            }
            if !cut
                && (item.is_dir
                    || self.cwd.as_bytes().starts_with(b"/dev")
                    || self.cwd.as_bytes().starts_with(b"/System/Kernel"))
            {
                self.set_status(
                    b"AegisDetect: Copying directories, devices, or kernel binaries is blocked",
                    StatusTone::Warn,
                );
                return;
            }
        }
        self.clip.op = if cut { ClipOp::Cut } else { ClipOp::Copy };
        self.clip.items[..actual_count].copy_from_slice(&items[..actual_count]);
        self.clip.count = actual_count;
        self.set_status(
            if cut {
                b"Cut selection to clipboard (select destination & Paste)"
            } else {
                b"Copied selection to clipboard"
            },
            StatusTone::Info,
        );
    }

    fn do_paste(&mut self) {
        let cwd = self.cwd;
        self.do_paste_to(cwd.as_bytes(), true);
    }

    fn do_paste_into_folder(&mut self) {
        if let Some(ent) = self.selected_entry().copied() {
            if ent.is_dir {
                let target = join_path(self.cwd.as_bytes(), ent.name.as_bytes());
                self.do_paste_to(target.as_bytes(), false);
            }
        }
    }

    fn do_paste_to(&mut self, dest_dir: &[u8], select_in_cwd: bool) {
        if self.clip.is_empty() {
            self.set_status(b"Clipboard is empty", StatusTone::Warn);
            return;
        }
        if !classify_zone(dest_dir).allows_file_write(self.root_rw) {
            self.set_status(
                b"Protected or read-only folder: Paste denied",
                StatusTone::Err,
            );
            return;
        }
        let op = self.clip.op;
        let count = self.clip.count;
        let batch_id = self.undo.begin_batch();
        let mut created_names = [StackStr::<64>::new(); MAX_CLIP_ITEMS];
        let mut created_count = 0usize;
        let mut last_err: Option<StackStr<96>> = None;

        for i in 0..count {
            let item = self.clip.items[i];
            if is_self_or_descendant(item.path.as_bytes(), dest_dir) {
                last_err = Some(StackStr::from_bytes(b"Cannot paste a folder into itself"));
                continue;
            }
            let dst = unique_dest_path(dest_dir, item.name.as_bytes(), item.is_dir);
            let res = match op {
                ClipOp::Copy => copy_item(item.path.as_bytes(), dst.as_bytes(), item.is_dir),
                ClipOp::Cut => rename_or_move(item.path.as_bytes(), dst.as_bytes()),
                ClipOp::None => Ok(()),
            };
            match res {
                Ok(()) => {
                    self.undo.push(UndoRecord {
                        kind: if op == ClipOp::Cut {
                            UndoKind::Move
                        } else {
                            UndoKind::Copy
                        },
                        batch_id,
                        src: item.path,
                        dst,
                        is_dir: item.is_dir,
                    });
                    if created_count < MAX_CLIP_ITEMS {
                        let base = dst.as_bytes().rsplit(|&b| b == b'/').next().unwrap_or(item.name.as_bytes());
                        created_names[created_count] = StackStr::from_bytes(base);
                        created_count += 1;
                    }
                }
                Err(e) => last_err = Some(e),
            }
        }

        if op == ClipOp::Cut && last_err.is_none() {
            self.clip.clear();
        }
        self.refresh();
        if select_in_cwd && created_count > 0 {
            self.select_by_names(&created_names, created_count);
        }
        if let Some(e) = last_err {
            self.set_status(e.as_bytes(), StatusTone::Err);
        } else {
            self.set_status(b"Pasted item(s) successfully", StatusTone::Ok);
        }
    }

    fn do_duplicate(&mut self) {
        if !self.zone().allows_file_write(self.root_rw) {
            self.set_status(b"Read-only folder: duplicate denied", StatusTone::Warn);
            return;
        }
        let mut items = [ClipItem::empty(); MAX_CLIP_ITEMS];
        let count = collect_simplified_selection(
            self.cwd.as_bytes(),
            &self.entries,
            &self.view_indices,
            self.view_count,
            &self.selected_multi,
            &mut items,
        );
        if count == 0 {
            self.set_status(b"Select one or more files to duplicate", StatusTone::Warn);
            return;
        }
        let batch_id = self.undo.begin_batch();
        let mut created_names = [StackStr::<64>::new(); MAX_CLIP_ITEMS];
        let mut created_count = 0usize;
        let mut last_err: Option<StackStr<96>> = None;

        for i in 0..count {
            let item = &items[i];
            let Some(ent_idx) = (0..self.entry_count).find(|&ei| self.entries[ei].name.as_bytes() == item.name.as_bytes()) else {
                continue;
            };
            let entry = self.entries[ent_idx];
            match duplicate_item(self.cwd.as_bytes(), &entry, &mut self.undo, batch_id) {
                Ok(new_name) => {
                    if created_count < MAX_CLIP_ITEMS {
                        created_names[created_count] = new_name;
                        created_count += 1;
                    }
                }
                Err(e) => last_err = Some(e),
            }
        }
        self.refresh();
        if created_count > 0 {
            self.select_by_names(&created_names, created_count);
        }
        if let Some(e) = last_err {
            self.set_status(e.as_bytes(), StatusTone::Err);
        } else {
            self.set_status(b"Duplicated item(s) with 'copy' suffix", StatusTone::Ok);
        }
    }

    fn do_trash(&mut self) {
        if self.selected_is_protected() || self.selected_is_user_app() {
            self.open_modal(ModalKind::ConfirmDelete);
            return;
        }
        if !self.zone().allows_file_write(self.root_rw) {
            self.set_status(b"Volume is read-only: move to Trash unavailable", StatusTone::Warn);
            return;
        }
        let prev_sel = self.selected.unwrap_or(0);
        let mut items = [ClipItem::empty(); MAX_CLIP_ITEMS];
        let count = collect_simplified_selection(
            self.cwd.as_bytes(),
            &self.entries,
            &self.view_indices,
            self.view_count,
            &self.selected_multi,
            &mut items,
        );
        if count == 0 {
            return;
        }
        let batch_id = self.undo.begin_batch();
        let mut last_err: Option<StackStr<96>> = None;
        for i in 0..count {
            let item = &items[i];
            if let Err(e) = trash_item(
                item.path.as_bytes(),
                item.name.as_bytes(),
                item.is_dir,
                self.cwd.as_bytes(),
                self.home_dir.as_bytes(),
                self.root_rw,
                &mut self.undo,
                batch_id,
            ) {
                last_err = Some(e);
            }
        }
        self.refresh();
        self.select_next_after_remove(prev_sel);
        if let Some(e) = last_err {
            self.set_status(e.as_bytes(), StatusTone::Err);
        } else {
            self.set_status(b"Moved to Trash (Ctrl+Z to Undo)", StatusTone::Ok);
        }
    }

    fn do_undo(&mut self) {
        match self.undo.undo_last_batch() {
            Ok((_count, focus_path)) => {
                self.refresh();
                if !focus_path.is_empty() {
                    if let Some(base) = focus_path.as_bytes().rsplit(|&b| b == b'/').next() {
                        let arr = [StackStr::from_bytes(base)];
                        self.select_by_names(&arr, 1);
                    }
                }
                self.set_status(b"Undid last file operation", StatusTone::Ok);
            }
            Err(e) => self.set_status(e.as_bytes(), StatusTone::Warn),
        }
    }

    fn open_modal(&mut self, kind: ModalKind) {
        let z = self.zone();
        match kind {
            ModalKind::NewFolder => {
                if !z.allows_dir_create() {
                    self.set_status(
                        b"AegisDetect: Folders can only be created under user home",
                        StatusTone::Warn,
                    );
                    return;
                }
            }
            ModalKind::NewFile => {
                if !z.allows_file_write(self.root_rw) {
                    let msg: &[u8] = if z.is_read_only() {
                        b"AegisDetect: Cannot create files inside protected system directories"
                    } else {
                        b"Volume is mounted read-only: use /tmp or remount rw"
                    };
                    self.set_status(msg, StatusTone::Warn);
                    return;
                }
            }
            ModalKind::Rename => {
                if self.selected_is_user_app() {
                    self.set_status(b"Use Remove App to unregister installed applications", StatusTone::Warn);
                    return;
                }
                if self.selected_is_protected() {
                    self.set_status(
                        b"AegisDetect: Protected or read-only item cannot be renamed",
                        StatusTone::Warn,
                    );
                    return;
                }
                if !z.allows_file_write(self.root_rw) {
                    self.set_status(
                        b"Volume is mounted read-only: rename unavailable",
                        StatusTone::Warn,
                    );
                    return;
                }
            }
            ModalKind::EditNote => {
                if !self.selected_is_editable_text() {
                    self.set_status(
                        b"Only writable user/tmp text files can be edited",
                        StatusTone::Warn,
                    );
                    return;
                }
            }
            ModalKind::MoveToNewFolder => {
                if !z.allows_dir_create() || !z.allows_file_write(self.root_rw) || self.selected_count() == 0 {
                    self.set_status(
                        b"Move to New Folder requires writable home directory and selection",
                        StatusTone::Warn,
                    );
                    return;
                }
            }
            ModalKind::ConfirmDelete => {
                if self.selected_is_protected() {
                    self.set_status(
                        b"AegisDetect: Protected system items cannot be deleted",
                        StatusTone::Err,
                    );
                    return;
                }
                if let Some(ent) = self.selected_entry() {
                    if !ent.is_dir && !z.allows_file_write(self.root_rw) {
                        self.set_status(
                            b"Volume is mounted read-only: delete files in /tmp or remount rw",
                            StatusTone::Warn,
                        );
                        return;
                    }
                }
            }
            ModalKind::None => {}
        }

        self.modal = kind;
        self.ctx_open = false;
        self.modal_input.clear();
        if kind == ModalKind::Rename {
            if let Some(ent) = self.selected_entry().copied() {
                self.modal_input.set(ent.name.as_bytes());
            }
        } else if kind == ModalKind::EditNote {
            let mut n = 0usize;
            for &b in &self.preview_buf[..self.preview_len] {
                if b == b'\n' || b == b'\r' {
                    break;
                }
                if (0x20..=0x7E).contains(&b) && self.modal_input.push_byte(b) {
                    n += 1;
                    if n >= 160 {
                        break;
                    }
                }
            }
        }
        self.focus = if kind == ModalKind::ConfirmDelete {
            FocusTarget::None
        } else {
            FocusTarget::ModalInput
        };
        self.dirty = true;
    }

    fn confirm_modal(&mut self) {
        let input = self.modal_input;
        let kind = self.modal;
        self.modal = ModalKind::None;
        self.focus = FocusTarget::None;

        match kind {
            ModalKind::NewFolder if !input.is_empty() => {
                let res = mkdir(self.cwd.as_bytes(), input.as_bytes());
                if res.is_ok() {
                    let batch_id = self.undo.begin_batch();
                    let dst = join_path(self.cwd.as_bytes(), input.as_bytes());
                    self.undo.push(UndoRecord {
                        kind: UndoKind::Mkdir,
                        batch_id,
                        src: self.cwd,
                        dst,
                        is_dir: true,
                    });
                }
                self.refresh();
                match res {
                    Ok(()) => {
                        let arr = [StackStr::from_bytes(input.as_bytes())];
                        self.select_by_names(&arr, 1);
                        self.set_status(b"Created folder", StatusTone::Ok);
                    }
                    Err(e) => self.set_status(e.as_bytes(), StatusTone::Err),
                }
            }
            ModalKind::NewFile if !input.is_empty() => {
                let res = create_file(self.cwd.as_bytes(), input.as_bytes());
                if res.is_ok() {
                    let batch_id = self.undo.begin_batch();
                    let dst = join_path(self.cwd.as_bytes(), input.as_bytes());
                    self.undo.push(UndoRecord {
                        kind: UndoKind::CreateFile,
                        batch_id,
                        src: self.cwd,
                        dst,
                        is_dir: false,
                    });
                }
                self.refresh();
                match res {
                    Ok(()) => {
                        let arr = [StackStr::from_bytes(input.as_bytes())];
                        self.select_by_names(&arr, 1);
                        self.set_status(b"Created file", StatusTone::Ok);
                    }
                    Err(e) => self.set_status(e.as_bytes(), StatusTone::Err),
                }
            }
            ModalKind::Rename if !input.is_empty() => {
                if let Some(ent) = self.selected_entry().copied() {
                    match validate_rename(ent.name.as_bytes(), input.as_bytes()) {
                        Err(reason) => {
                            self.set_status(reason, StatusTone::Warn);
                        }
                        Ok(warn) => {
                            let src = join_path(self.cwd.as_bytes(), ent.name.as_bytes());
                            let dst = join_path(self.cwd.as_bytes(), input.as_bytes());
                            let res = rename_or_move(src.as_bytes(), dst.as_bytes());
                            if res.is_ok() {
                                let batch_id = self.undo.begin_batch();
                                self.undo.push(UndoRecord {
                                    kind: UndoKind::Rename,
                                    batch_id,
                                    src,
                                    dst,
                                    is_dir: ent.is_dir,
                                });
                            }
                            self.refresh();
                            match res {
                                Ok(()) => {
                                    let arr = [StackStr::from_bytes(input.as_bytes())];
                                    self.select_by_names(&arr, 1);
                                    if let Some(w) = warn {
                                        self.set_status(w, StatusTone::Warn);
                                    } else {
                                        self.set_status(b"Renamed item", StatusTone::Ok);
                                    }
                                }
                                Err(e) => self.set_status(e.as_bytes(), StatusTone::Err),
                            }
                        }
                    }
                }
            }
            ModalKind::MoveToNewFolder if !input.is_empty() => {
                let folder_name = input.as_bytes();
                let new_dir = join_path(self.cwd.as_bytes(), folder_name);
                if let Err(e) = mkdir(self.cwd.as_bytes(), folder_name) {
                    self.set_status(e.as_bytes(), StatusTone::Err);
                } else {
                    let mut items = [ClipItem::empty(); MAX_CLIP_ITEMS];
                    let count = collect_simplified_selection(
                        self.cwd.as_bytes(),
                        &self.entries,
                        &self.view_indices,
                        self.view_count,
                        &self.selected_multi,
                        &mut items,
                    );
                    let batch_id = self.undo.begin_batch();
                    let mut last_err: Option<StackStr<96>> = None;
                    for i in 0..count {
                        let item = &items[i];
                        let dst = unique_dest_path(new_dir.as_bytes(), item.name.as_bytes(), item.is_dir);
                        match rename_or_move(item.path.as_bytes(), dst.as_bytes()) {
                            Ok(()) => {
                                self.undo.push(UndoRecord {
                                    kind: UndoKind::Move,
                                    batch_id,
                                    src: item.path,
                                    dst,
                                    is_dir: item.is_dir,
                                });
                            }
                            Err(e) => last_err = Some(e),
                        }
                    }
                    self.refresh();
                    let arr = [StackStr::from_bytes(folder_name)];
                    self.select_by_names(&arr, 1);
                    if let Some(e) = last_err {
                        self.set_status(e.as_bytes(), StatusTone::Err);
                    } else {
                        self.set_status(b"Moved selection to new folder", StatusTone::Ok);
                    }
                }
            }
            ModalKind::EditNote => {
                if let Some(ent) = self.selected_entry().copied() {
                    let target = join_path(self.cwd.as_bytes(), ent.name.as_bytes());
                    let res = write_file(target.as_bytes(), input.as_bytes());
                    self.refresh();
                    match res {
                        Ok(()) => self.set_status(b"Saved text note", StatusTone::Ok),
                        Err(e) => self.set_status(e.as_bytes(), StatusTone::Err),
                    }
                }
            }
            ModalKind::ConfirmDelete => {
                let prev_sel = self.selected.unwrap_or(0);
                let mut items = [ClipItem::empty(); MAX_CLIP_ITEMS];
                let count = collect_simplified_selection(
                    self.cwd.as_bytes(),
                    &self.entries,
                    &self.view_indices,
                    self.view_count,
                    &self.selected_multi,
                    &mut items,
                );
                if count <= 1 {
                    if let Some(ent) = self.selected_entry().copied() {
                        let target = join_path(self.cwd.as_bytes(), ent.name.as_bytes());
                        if self.selected_is_user_app() {
                            let removed = remove_application(target.as_bytes());
                            if removed {
                                self.clear_selection();
                                self.set_status(b"Removed user-installed app", StatusTone::Ok);
                            } else {
                                self.set_status(
                                    b"App removal rejected; close it and check the volume",
                                    StatusTone::Err,
                                );
                            }
                        } else {
                            let res = delete_item(target.as_bytes(), ent.is_dir);
                            match res {
                                Ok(()) => self.set_status(b"Deleted item", StatusTone::Ok),
                                Err(e) => self.set_status(e.as_bytes(), StatusTone::Err),
                            }
                        }
                        self.refresh();
                        self.select_next_after_remove(prev_sel);
                    }
                } else {
                    let mut last_err: Option<StackStr<96>> = None;
                    for i in 0..count {
                        let item = &items[i];
                        if let Err(e) = delete_item(item.path.as_bytes(), item.is_dir) {
                            last_err = Some(e);
                        }
                    }
                    self.refresh();
                    self.select_next_after_remove(prev_sel);
                    if let Some(e) = last_err {
                        self.set_status(e.as_bytes(), StatusTone::Err);
                    } else {
                        self.set_status(b"Deleted selected items", StatusTone::Ok);
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    // ========================================================================
    // Event Handling
    // ========================================================================

    pub fn handle_pointer(&mut self, x: i32, y: i32, buttons: u32) {
        self.mouse_x = x;
        self.mouse_y = y;

        let cls_cx = self.width - 20;
        let max_cx = self.width - 42;
        let min_cx = self.width - 64;
        let btn_cy = TITLEBAR_H / 2;

        let new_hover_btn = if dist_sq(x, y, cls_cx, btn_cy) <= 100 {
            3
        } else if dist_sq(x, y, max_cx, btn_cy) <= 100 {
            2
        } else if dist_sq(x, y, min_cx, btn_cy) <= 100 {
            1
        } else {
            0
        };
        if new_hover_btn != self.hovered_win_btn {
            self.hovered_win_btn = new_hover_btn;
            self.dirty = true;
        }

        let new_hover_item = self.hit_test_item(x, y);
        if new_hover_item != self.hovered_item {
            self.hovered_item = new_hover_item;
            self.dirty = true;
        }

        let left_down = (buttons & BTN_LEFT) != 0 && (self.prev_buttons & BTN_LEFT) == 0;
        let left_released = (buttons & BTN_LEFT) == 0 && (self.prev_buttons & BTN_LEFT) != 0;
        let right_down = (buttons & BTN_RIGHT) != 0 && (self.prev_buttons & BTN_RIGHT) == 0;
        let wheel = ((buttons >> 8) & 0xFF) as u8 as i8;
        self.prev_buttons = buttons;

        if (buttons & BTN_LEFT) != 0 && self.drag_source.is_some() {
            let dx = x - self.drag_origin.0;
            let dy = y - self.drag_origin.1;
            if dx * dx + dy * dy >= 36 {
                self.drag_moved = true;
                self.dirty = true;
            }
        }
        if left_released {
            if let Some(source) = self.drag_source.take() {
                if self.drag_moved {
                    if let Some(target) = self.hit_test_item(x, y) {
                        self.drop_item_on_folder(source, target);
                    }
                }
                self.drag_moved = false;
            }
        }

        if wheel != 0 && self.modal == ModalKind::None && self.max_scroll() > 0 {
            self.scroll_by((wheel as i32) * 36);
        }

        if left_down {
            self.on_left_click(x, y, new_hover_btn);
        } else if right_down {
            self.on_right_click(x, y);
        }
    }

    fn on_left_click(&mut self, x: i32, y: i32, win_btn: u8) {
        if win_btn == 3 {
            self.should_exit = true;
            return;
        }

        // 1. Modal dialog buttons
        if self.modal != ModalKind::None {
            let (mw, mh) = if self.modal == ModalKind::EditNote {
                (440, 178)
            } else {
                (380, 158)
            };
            let mx = (self.width - mw) / 2;
            let my = (self.height - mh) / 2;
            if x >= mx + mw - 96 && x <= mx + mw - 16 && y >= my + mh - 42 && y <= my + mh - 14 {
                self.confirm_modal();
                return;
            }
            if x >= mx + mw - 184 && x <= mx + mw - 104 && y >= my + mh - 42 && y <= my + mh - 14 {
                self.modal = ModalKind::None;
                self.focus = FocusTarget::None;
                self.dirty = true;
                return;
            }
            return;
        }

        // 2. Context Menu click
        if self.ctx_open {
            if self.handle_context_menu_click(x, y) {
                return;
            }
            self.ctx_open = false;
            self.dirty = true;
        }

        // 3. Titlebar navigation & path bar
        if y < TITLEBAR_H {
            self.focus = FocusTarget::None;
            if x >= 164 && x < 190 {
                self.go_back();
                return;
            }
            if x >= 194 && x < 220 {
                self.go_forward();
                return;
            }
            if x >= 224 && x < 250 {
                self.go_up();
                return;
            }
            if x >= 254 && x < 280 {
                self.refresh();
                self.set_status(b"Refreshed directory & volume status", StatusTone::Info);
                return;
            }
            let path_x = 288;
            let path_w = (self.width - 82 - path_x).max(120);
            if x >= path_x && x < path_x + path_w {
                self.focus = FocusTarget::PathBar;
                self.path_input = self.cwd;
                self.dirty = true;
                return;
            }
            return;
        }

        // 4. Toolbar actions
        if y >= TITLEBAR_H && y < TITLEBAR_H + TOOLBAR_H {
            self.focus = FocusTarget::None;
            if x >= 12 && x < 94 {
                self.open_modal(ModalKind::NewFolder);
                return;
            }
            if x >= 100 && x < 172 {
                self.open_modal(ModalKind::NewFile);
                return;
            }
            if x >= 178 && x < 244 {
                self.do_paste();
                return;
            }
            if x >= 250 && x < 324 {
                self.show_inspector = !self.show_inspector;
                self.update_preview();
                self.dirty = true;
                return;
            }

            let search_w = 156;
            let search_x = self.width - search_w - 14;
            if x >= search_x && x < search_x + search_w {
                if !self.search_input.is_empty() && x >= search_x + search_w - 22 {
                    self.search_input.clear();
                    self.rebuild_view();
                } else {
                    self.focus = FocusTarget::SearchBar;
                    self.dirty = true;
                }
                return;
            }

            let sort_x = search_x - 94;
            if x >= sort_x && x < sort_x + 88 {
                if x >= sort_x + 68 {
                    self.sort_asc = !self.sort_asc;
                } else {
                    self.sort_by = match self.sort_by {
                        SortBy::Name => SortBy::Size,
                        SortBy::Size => SortBy::Type,
                        SortBy::Type => SortBy::Name,
                    };
                }
                self.rebuild_view();
                return;
            }

            let view_x = sort_x - 64;
            if x >= view_x && x < view_x + 58 {
                self.view_mode = if x < view_x + 29 {
                    ViewMode::Grid
                } else {
                    ViewMode::List
                };
                self.clamp_scroll();
                self.dirty = true;
                return;
            }
            return;
        }

        self.focus = FocusTarget::None;

        // 5. Sidebar Quick Access (PERSONAL)
        let body_top = TITLEBAR_H + TOOLBAR_H;
        if x < SIDEBAR_W && y >= body_top && y < self.height - STATUSBAR_H {
            let p_start = body_top + 28;
            for (i, place) in PERSONAL_PLACES.iter().enumerate() {
                let py = p_start + (i as i32) * 30;
                if y >= py && y < py + 26 {
                    let target = self.place_path(place);
                    self.navigate_to(target.as_bytes());
                    return;
                }
            }
            return;
        }

        // 6. Inspector Quick Actions
        if self.show_inspector && x >= self.width - INSPECTOR_W {
            let ix = self.width - INSPECTOR_W;
            let iy = body_top;
            let by1 = iy + 138;
            let by2 = iy + 170;
            if self.selected.is_some() {
                if y >= by1 && y <= by1 + 26 {
                    if x >= ix + 12 && x < ix + 86 {
                        self.open_selected();
                    } else if x >= ix + 92 && x < ix + 162 {
                        self.open_modal(ModalKind::Rename);
                    } else if x >= ix + 168 && x < ix + INSPECTOR_W - 12 {
                        self.open_modal(ModalKind::ConfirmDelete);
                    }
                } else if y >= by2 && y <= by2 + 26 {
                    if x >= ix + 12 && x < ix + 86 {
                        self.do_copy(false);
                    } else if x >= ix + 92 && x < ix + 162 {
                        self.do_copy(true);
                    } else if x >= ix + 168 && x < ix + INSPECTOR_W - 12 {
                        self.open_modal(ModalKind::EditNote);
                    }
                }
            }
            return;
        }

        // 7. Canvas Scrollbar click
        let (cx, cy, cw, ch) = self.content_rect();
        if self.max_scroll() > 0
            && x >= cx + cw - SCROLLBAR_W
            && x < cx + cw
            && y >= cy
            && y < cy + ch
        {
            if y < cy + ch / 2 {
                self.scroll_by(-84);
            } else {
                self.scroll_by(84);
            }
            return;
        }

        // 8. Main File Canvas (select / double-click to open)
        if let Some(hit) = self.hit_test_item(x, y) {
            let is_double = self.last_click_idx == Some(hit)
                && self.tick.wrapping_sub(self.last_click_tick) < 35;
            if !self.selected_multi[hit] || is_double {
                self.select_single(hit);
            } else {
                self.selected = Some(hit);
            }
            self.drag_source = if self.selected_is_user_app() {
                None
            } else {
                Some(hit)
            };
            self.drag_origin = (x, y);
            self.drag_moved = false;
            self.last_click_idx = Some(hit);
            self.last_click_tick = self.tick;
            self.update_preview();
            self.dirty = true;
            if is_double {
                self.open_selected();
            }
        } else {
            self.clear_selection();
            self.dirty = true;
        }
    }

    fn drop_item_on_folder(&mut self, source_view: usize, target_view: usize) {
        if source_view == target_view
            || source_view >= self.view_count
            || target_view >= self.view_count
        {
            return;
        }
        let Some(target) = self.entries.get(self.view_indices[target_view]).copied() else {
            return;
        };
        if !supports_dropping(self.cwd.as_bytes(), &target, self.root_rw) {
            self.set_status(
                b"Protected or read-only destination: move blocked",
                StatusTone::Warn,
            );
            return;
        }
        let target_dir = join_path(self.cwd.as_bytes(), target.name.as_bytes());
        let mut items = [ClipItem::empty(); MAX_CLIP_ITEMS];
        let mut count = if self.selected_multi[source_view] {
            collect_simplified_selection(
                self.cwd.as_bytes(),
                &self.entries,
                &self.view_indices,
                self.view_count,
                &self.selected_multi,
                &mut items,
            )
        } else {
            0
        };
        if count == 0 {
            let Some(source) = self.entries.get(self.view_indices[source_view]).copied() else {
                return;
            };
            items[0] = ClipItem {
                path: join_path(self.cwd.as_bytes(), source.name.as_bytes()),
                name: source.name,
                is_dir: source.is_dir,
            };
            count = 1;
        }

        let batch_id = self.undo.begin_batch();
        let mut last_err: Option<StackStr<96>> = None;
        for i in 0..count {
            let item = &items[i];
            if is_self_or_descendant(item.path.as_bytes(), target_dir.as_bytes()) {
                last_err = Some(StackStr::from_bytes(b"Cannot drop a folder into itself"));
                continue;
            }
            if (self.cwd.as_bytes().ends_with(b"/Applications")
                && item.name.as_bytes().windows(14).any(|w| w.eq_ignore_ascii_case(b".apapplication")))
                || fs::is_entry_protected(self.cwd.as_bytes(), item.name.as_bytes())
            {
                last_err = Some(StackStr::from_bytes(b"Protected item cannot be moved"));
                continue;
            }
            let destination = unique_dest_path(target_dir.as_bytes(), item.name.as_bytes(), item.is_dir);
            match rename_or_move(item.path.as_bytes(), destination.as_bytes()) {
                Ok(()) => {
                    self.undo.push(UndoRecord {
                        kind: UndoKind::Move,
                        batch_id,
                        src: item.path,
                        dst: destination,
                        is_dir: item.is_dir,
                    });
                }
                Err(error) => last_err = Some(error),
            }
        }
        self.refresh();
        if let Some(error) = last_err {
            self.set_status(error.as_bytes(), StatusTone::Err);
        } else {
            self.set_status(b"Moved item(s) into folder", StatusTone::Ok);
        }
        self.dirty = true;
    }

    fn on_right_click(&mut self, x: i32, y: i32) {
        if self.modal != ModalKind::None {
            return;
        }
        if let Some(hit) = self.hit_test_item(x, y) {
            if !self.selected_multi[hit] {
                self.select_single(hit);
            } else {
                self.selected = Some(hit);
            }
            self.update_preview();
        }
        self.ctx_open = true;
        self.ctx_x = x.min(self.width - 188).max(8);
        self.ctx_y = y.min(self.height - 376).max(TITLEBAR_H);
        self.dirty = true;
    }

    fn handle_context_menu_click(&mut self, x: i32, y: i32) -> bool {
        let mw = 180;
        let item_h = 26;
        let items = 14;
        let mh = items * item_h + 12;
        if x < self.ctx_x || x > self.ctx_x + mw || y < self.ctx_y || y > self.ctx_y + mh {
            return false;
        }
        let idx = (y - self.ctx_y - 6) / item_h;
        self.ctx_open = false;
        match idx {
            0 => self.open_selected(),
            1 => self.open_modal(ModalKind::EditNote),
            2 => self.open_modal(ModalKind::Rename),
            3 => self.do_copy(false),
            4 => self.do_copy(true),
            5 => {
                if self.selected_count() == 1 && self.selected_entry().is_some_and(|e| e.is_dir) {
                    self.do_paste_into_folder();
                } else {
                    self.do_paste();
                }
            }
            6 => self.do_duplicate(),
            7 => self.open_modal(ModalKind::MoveToNewFolder),
            8 => self.do_trash(),
            9 => self.open_modal(ModalKind::ConfirmDelete),
            10 => self.do_undo(),
            11 => self.open_modal(ModalKind::NewFolder),
            12 => self.open_modal(ModalKind::NewFile),
            13 => {
                if let Some(entry) = self.selected_entry().copied() {
                    if !entry.is_protected && self.zone().allows_file_write(self.root_rw) {
                        let source = join_path(self.cwd.as_bytes(), entry.name.as_bytes());
                        if entry.ext_bytes().eq_ignore_ascii_case(b"apapplication") {
                            let installed_here = self.cwd.as_bytes().ends_with(b"/Applications");
                            let success = if installed_here {
                                remove_application(source.as_bytes())
                            } else {
                                install_application(source.as_bytes())
                            };
                            if success && installed_here {
                                self.set_status(b"User app removed from the launcher", StatusTone::Ok);
                            } else if success {
                                self.set_status(
                                    b"Verified app installed; open the Applications menu",
                                    StatusTone::Ok,
                                );
                            } else {
                                self.set_status(
                                    b"Install rejected: check trust, size, and volume state",
                                    StatusTone::Err,
                                );
                            }
                        } else {
                            match fs::extract_tar(source.as_bytes(), self.cwd.as_bytes()) {
                                Ok(message) => self.set_status(message.as_bytes(), StatusTone::Ok),
                                Err(error) => self.set_status(error.as_bytes(), StatusTone::Err),
                            }
                        }
                        self.refresh();
                    } else {
                        self.set_status(
                            b"Protected or read-only folder: extraction denied",
                            StatusTone::Warn,
                        );
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
        true
    }

    pub fn handle_key(&mut self, key: u8) {
        if self.focus == FocusTarget::ModalInput {
            match key {
                0x1B => {
                    self.modal = ModalKind::None;
                    self.focus = FocusTarget::None;
                }
                b'\r' | b'\n' => self.confirm_modal(),
                0x08 | 0x7F => {
                    self.modal_input.pop_byte();
                }
                b if (0x20..=0x7E).contains(&b) => {
                    self.modal_input.push_byte(b);
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }

        if self.focus == FocusTarget::PathBar {
            match key {
                0x1B => self.focus = FocusTarget::None,
                b'\r' | b'\n' => {
                    let target = self.path_input;
                    self.focus = FocusTarget::None;
                    self.navigate_to(target.as_bytes());
                }
                0x08 | 0x7F => {
                    self.path_input.pop_byte();
                }
                b if (0x20..=0x7E).contains(&b) => {
                    self.path_input.push_byte(b);
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }

        if self.focus == FocusTarget::SearchBar {
            match key {
                0x1B => {
                    self.focus = FocusTarget::None;
                    self.search_input.clear();
                    self.rebuild_view();
                }
                b'\r' | b'\n' => self.focus = FocusTarget::None,
                0x08 | 0x7F => {
                    self.search_input.pop_byte();
                    self.rebuild_view();
                }
                b if (0x20..=0x7E).contains(&b) => {
                    self.search_input.push_byte(b);
                    self.rebuild_view();
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }

        if self.modal == ModalKind::ConfirmDelete {
            if key == b'\r' || key == b'\n' || key == b'y' || key == b'Y' {
                self.confirm_modal();
            } else if key == 0x1B || key == b'n' || key == b'N' {
                self.modal = ModalKind::None;
                self.dirty = true;
            }
            return;
        }

        match key {
            0x01 => self.select_all(),
            0x03 => self.do_copy(false),
            0x04 => self.do_duplicate(),
            0x18 => self.do_copy(true),
            0x16 => self.do_paste(),
            0x1A => self.do_undo(),
            0x06 | b'/' => {
                self.focus = FocusTarget::SearchBar;
                self.dirty = true;
            }
            0x0C => {
                self.focus = FocusTarget::PathBar;
                self.path_input = self.cwd;
                self.dirty = true;
            }
            0x0E => self.open_modal(ModalKind::NewFile),
            b'n' | b'N' => self.open_modal(ModalKind::NewFolder),
            b'e' | b'E' => self.open_modal(ModalKind::EditNote),
            b'r' | b'R' => self.open_modal(ModalKind::Rename),
            b' ' => {
                if let Some(sel) = self.selected {
                    self.toggle_select(sel);
                    self.dirty = true;
                }
            }
            0x7F => self.do_trash(),
            b'x' | b'X' => self.open_modal(ModalKind::ConfirmDelete),
            0x08 => self.go_up(),
            b'\r' | b'\n' => self.open_selected(),
            0x1B => {
                self.ctx_open = false;
                self.clear_selection();
                self.dirty = true;
            }
            b'j' | b'J' => self.move_selection(1),
            b'k' | b'K' => self.move_selection(-1),
            _ => {}
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.view_count == 0 {
            return;
        }
        let next = match self.selected {
            Some(i) => (i as isize + delta).clamp(0, (self.view_count - 1) as isize) as usize,
            None => 0,
        };
        self.select_single(next);
        self.ensure_selected_visible();
        self.update_preview();
        self.dirty = true;
    }

    // ========================================================================
    // Layout, Scrolling & Hit-testing
    // ========================================================================

    fn content_rect(&self) -> (i32, i32, i32, i32) {
        let x = SIDEBAR_W;
        let top_extra = if self.has_banner() { BANNER_H } else { 0 };
        let y = TITLEBAR_H + TOOLBAR_H + top_extra;
        let right_pad = if self.show_inspector { INSPECTOR_W } else { 0 };
        let w = (self.width - x - right_pad).max(120);
        let h = (self.height - y - STATUSBAR_H).max(80);
        (x, y, w, h)
    }

    fn content_total_height(&self, cw: i32) -> i32 {
        match self.view_mode {
            ViewMode::Grid => {
                let pad = 14;
                let cell_w = 114;
                let cell_h = 108;
                let gap = 10;
                let usable = (cw - SCROLLBAR_W).max(120);
                let cols = ((usable - pad * 2 + gap) / (cell_w + gap)).max(1);
                let rows = ((self.view_count as i32) + cols - 1) / cols;
                if rows == 0 {
                    0
                } else {
                    pad * 2 + rows * cell_h + (rows - 1) * gap
                }
            }
            ViewMode::List => 28 + (self.view_count as i32) * 30,
        }
    }

    fn max_scroll(&self) -> i32 {
        let (_, _, cw, ch) = self.content_rect();
        (self.content_total_height(cw) - ch).max(0)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_y = self.scroll_y.clamp(0, self.max_scroll());
    }

    fn scroll_by(&mut self, dy: i32) {
        self.scroll_y = (self.scroll_y + dy).clamp(0, self.max_scroll());
        self.dirty = true;
    }

    fn ensure_selected_visible(&mut self) {
        let Some(sel) = self.selected else {
            return;
        };
        let (_, _, cw, ch) = self.content_rect();
        match self.view_mode {
            ViewMode::Grid => {
                let pad = 14;
                let cell_w = 114;
                let cell_h = 108;
                let gap = 10;
                let cols = ((cw - SCROLLBAR_W - pad * 2 + gap) / (cell_w + gap)).max(1);
                let row = (sel as i32) / cols;
                let top = pad + row * (cell_h + gap);
                let bot = top + cell_h;
                if top < self.scroll_y {
                    self.scroll_y = top;
                } else if bot > self.scroll_y + ch {
                    self.scroll_y = bot - ch;
                }
            }
            ViewMode::List => {
                let top = (sel as i32) * 30;
                let bot = top + 30;
                let vis_h = (ch - 28).max(30);
                if top < self.scroll_y {
                    self.scroll_y = top;
                } else if bot > self.scroll_y + vis_h {
                    self.scroll_y = bot - vis_h;
                }
            }
        }
        self.clamp_scroll();
    }

    fn hit_test_item(&self, mx: i32, my: i32) -> Option<usize> {
        let (cx, cy, cw, ch) = self.content_rect();
        let usable_w = cw
            - if self.max_scroll() > 0 {
                SCROLLBAR_W
            } else {
                0
            };
        if mx < cx || mx >= cx + usable_w || my < cy || my >= cy + ch {
            return None;
        }
        match self.view_mode {
            ViewMode::Grid => {
                let pad = 14;
                let cell_w = 114;
                let cell_h = 108;
                let gap = 10;
                let cols = ((usable_w - pad * 2 + gap) / (cell_w + gap)).max(1);
                let rx = mx - (cx + pad);
                let ry = my - (cy + pad) + self.scroll_y;
                if rx < 0 || ry < 0 {
                    return None;
                }
                let col = rx / (cell_w + gap);
                let row = ry / (cell_h + gap);
                if col >= cols || rx % (cell_w + gap) >= cell_w || ry % (cell_h + gap) >= cell_h {
                    return None;
                }
                let idx = (row * cols + col) as usize;
                (idx < self.view_count).then_some(idx)
            }
            ViewMode::List => {
                let header_h = 28;
                if my < cy + header_h {
                    return None;
                }
                let ry = my - (cy + header_h) + self.scroll_y;
                if ry < 0 {
                    return None;
                }
                let idx = (ry / 30) as usize;
                (idx < self.view_count).then_some(idx)
            }
        }
    }

    // ========================================================================
    // Rendering
    // ========================================================================

    pub fn render(&mut self, buf: &mut [u32]) {
        let bw = self.width;
        let bh = self.height;

        // 1. Live Aero Glass Regions
        fill_rounded_rect_raw(buf, bw, bh, 0, 0, bw, TITLEBAR_H, 0, COL_BG_HEADER);
        fill_rounded_rect_raw(buf, bw, bh, 0, TITLEBAR_H, bw, TOOLBAR_H, 0, COL_BG_TOOLBAR);
        fill_rounded_rect_raw(
            buf,
            bw,
            bh,
            0,
            TITLEBAR_H + TOOLBAR_H,
            SIDEBAR_W,
            bh - TITLEBAR_H - TOOLBAR_H - STATUSBAR_H,
            0,
            COL_BG_SIDEBAR,
        );
        fill_rounded_rect_raw(
            buf,
            bw,
            bh,
            SIDEBAR_W,
            TITLEBAR_H + TOOLBAR_H,
            bw - SIDEBAR_W,
            bh - TITLEBAR_H - TOOLBAR_H - STATUSBAR_H,
            0,
            COL_BG_CANVAS,
        );
        fill_rounded_rect_raw(
            buf,
            bw,
            bh,
            0,
            bh - STATUSBAR_H,
            bw,
            STATUSBAR_H,
            0,
            COL_BG_STATUS,
        );

        draw_line_h(buf, bw, bh, 0, TITLEBAR_H - 1, bw, COL_BORDER_SUBTLE);
        draw_line_h(
            buf,
            bw,
            bh,
            0,
            TITLEBAR_H + TOOLBAR_H - 1,
            bw,
            COL_BORDER_SUBTLE,
        );
        draw_line_v(
            buf,
            bw,
            bh,
            SIDEBAR_W - 1,
            TITLEBAR_H + TOOLBAR_H,
            bh - TITLEBAR_H - TOOLBAR_H - STATUSBAR_H,
            COL_BORDER_SUBTLE,
        );
        draw_line_h(buf, bw, bh, 0, bh - STATUSBAR_H, bw, COL_BORDER_SUBTLE);

        // 2. Render sections
        self.render_titlebar(buf, bw, bh);
        self.render_toolbar(buf, bw, bh);
        if self.has_banner() {
            self.render_protection_banner(buf, bw, bh);
        }
        self.render_sidebar(buf, bw, bh);
        self.render_files(buf, bw, bh);
        if self.show_inspector {
            self.render_inspector(buf, bw, bh);
        }
        self.render_statusbar(buf, bw, bh);

        if self.ctx_open {
            self.render_context_menu(buf, bw, bh);
        }
        if self.modal != ModalKind::None {
            self.render_modal(buf, bw, bh);
        }

        stroke_rounded_rect(buf, bw, bh, 0, 0, bw, bh, 1, COL_BORDER_SUBTLE);
        self.dirty = false;
    }

    fn render_titlebar(&self, buf: &mut [u32], bw: i32, bh: i32) {
        draw_purple_files_logo(buf, bw, bh, 14, 13);
        font::draw_str(buf, bw, bh, 44, 15, b"Purple Files", COL_TEXT_PRIMARY);

        let can_back = self.history_idx > 0;
        let can_fwd = self.history_idx + 1 < self.history_len;
        let can_up = self.cwd.as_bytes() != b"/";

        self.draw_nav_pill(buf, bw, bh, 164, 9, 26, 26, can_back);
        draw_arrow_left(
            buf,
            bw,
            bh,
            177,
            22,
            if can_back {
                COL_TEXT_PRIMARY
            } else {
                COL_TEXT_MUTED
            },
        );

        self.draw_nav_pill(buf, bw, bh, 194, 9, 26, 26, can_fwd);
        draw_arrow_right(
            buf,
            bw,
            bh,
            207,
            22,
            if can_fwd {
                COL_TEXT_PRIMARY
            } else {
                COL_TEXT_MUTED
            },
        );

        self.draw_nav_pill(buf, bw, bh, 224, 9, 26, 26, can_up);
        draw_arrow_up(
            buf,
            bw,
            bh,
            237,
            22,
            if can_up {
                COL_TEXT_PRIMARY
            } else {
                COL_TEXT_MUTED
            },
        );

        self.draw_nav_pill(buf, bw, bh, 254, 9, 26, 26, true);
        draw_refresh_glyph(buf, bw, bh, 267, 22, COL_ACCENT_LIGHT);

        let path_x = 288;
        let path_w = (bw - 82 - path_x).max(120);
        let path_bg = if self.focus == FocusTarget::PathBar {
            argb(0xEE, 0x2B, 0x22, 0x47)
        } else {
            COL_BG_SURFACE
        };
        fill_rounded_rect(buf, bw, bh, path_x, 8, path_w, 28, 7, path_bg);
        stroke_rounded_rect(
            buf,
            bw,
            bh,
            path_x,
            8,
            path_w,
            28,
            7,
            if self.focus == FocusTarget::PathBar {
                COL_BORDER_ACCENT
            } else {
                COL_BORDER_SUBTLE
            },
        );
        let mut text_x = path_x + 10;
        if self.zone().is_read_only() && self.focus != FocusTarget::PathBar {
            draw_lock_glyph(buf, bw, bh, path_x + 8, 16, COL_PROTECT_AMBER);
            text_x += 14;
        }
        let display_path = if self.focus == FocusTarget::PathBar {
            self.path_input.as_bytes()
        } else {
            self.cwd.as_bytes()
        };
        font::draw_str_truncated(
            buf,
            bw,
            bh,
            text_x,
            15,
            display_path,
            path_x + path_w - text_x - 8,
            COL_TEXT_PRIMARY,
        );

        draw_mac_window_buttons_right(
            buf,
            bw,
            bh,
            bw - 64,
            bw - 42,
            bw - 20,
            TITLEBAR_H / 2,
            self.hovered_win_btn,
            self.is_maximized,
        );
    }

    fn draw_nav_pill(
        &self,
        buf: &mut [u32],
        bw: i32,
        bh: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        enabled: bool,
    ) {
        let col = if enabled {
            COL_BG_SURFACE
        } else {
            COL_BG_SURFACE_DIM
        };
        fill_rounded_rect(buf, bw, bh, x, y, w, h, 6, col);
        stroke_rounded_rect(buf, bw, bh, x, y, w, h, 6, COL_BORDER_SUBTLE);
    }

    fn render_toolbar(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let ty = TITLEBAR_H + 7;
        let z = self.zone();
        let can_mkdir = z.allows_dir_create();
        let can_mkfile = z.allows_file_write(self.root_rw);
        let can_paste = can_mkfile && !self.clip.is_empty();

        self.draw_btn(buf, bw, bh, 12, ty, 82, 28, b"+ Folder", false, can_mkdir);
        self.draw_btn(buf, bw, bh, 100, ty, 72, 28, b"+ File", false, can_mkfile);
        self.draw_btn(buf, bw, bh, 178, ty, 66, 28, b"Paste", can_paste, can_paste);
        self.draw_btn(
            buf,
            bw,
            bh,
            250,
            ty,
            74,
            28,
            b"Inspect",
            self.show_inspector,
            true,
        );

        let search_w = 156;
        let search_x = bw - search_w - 14;
        let sort_x = search_x - 94;
        let view_x = sort_x - 64;

        // Zone policy pill if space permits
        let pill_x = 332;
        let pill_avail = view_x - pill_x - 8;
        if pill_avail >= 112 {
            let (badge_col, badge_bg) = match z {
                ZonePolicy::SystemProtected => (COL_PROTECT_AMBER, argb(0x45, 0xF5, 0x9E, 0x0B)),
                ZonePolicy::KernelVirtual => (COL_KERNEL_CYAN, argb(0x40, 0x38, 0xBD, 0xF8)),
                ZonePolicy::RootImmutable => (COL_TEXT_SECONDARY, argb(0x40, 0x94, 0xA3, 0xB8)),
                ZonePolicy::UserHome if !self.root_rw => {
                    (COL_PROTECT_AMBER, argb(0x35, 0xF5, 0x9E, 0x0B))
                }
                _ => (COL_WRITABLE_GREEN, argb(0x38, 0x34, 0xD3, 0x99)),
            };
            let label = z.badge_text(self.root_rw);
            let pill_w = (font::measure_str(label) + 30).min(pill_avail);
            fill_rounded_rect(buf, bw, bh, pill_x, ty + 2, pill_w, 24, 6, badge_bg);
            stroke_rounded_rect(buf, bw, bh, pill_x, ty + 2, pill_w, 24, 6, badge_col);
            draw_shield_glyph(buf, bw, bh, pill_x + 7, ty + 10, badge_col);
            font::draw_str_truncated(
                buf,
                bw,
                bh,
                pill_x + 21,
                ty + 7,
                label,
                pill_w - 26,
                badge_col,
            );
        }

        // View toggle (Grid / List)
        fill_rounded_rect(buf, bw, bh, view_x, ty, 58, 28, 6, COL_BG_SURFACE);
        stroke_rounded_rect(buf, bw, bh, view_x, ty, 58, 28, 6, COL_BORDER_SUBTLE);
        if self.view_mode == ViewMode::Grid {
            fill_rounded_rect(buf, bw, bh, view_x + 2, ty + 2, 26, 24, 5, COL_ACCENT);
        } else {
            fill_rounded_rect(buf, bw, bh, view_x + 30, ty + 2, 26, 24, 5, COL_ACCENT);
        }
        draw_grid_glyph(buf, bw, bh, view_x + 15, ty + 14, COL_TEXT_PRIMARY);
        draw_list_glyph(buf, bw, bh, view_x + 43, ty + 14, COL_TEXT_PRIMARY);

        // Sort button + asc/desc arrow
        let sort_label: &[u8] = match self.sort_by {
            SortBy::Name => b"Name",
            SortBy::Size => b"Size",
            SortBy::Type => b"Type",
        };
        self.draw_btn(buf, bw, bh, sort_x, ty, 88, 28, b"", false, true);
        font::draw_str(
            buf,
            bw,
            bh,
            sort_x + 12,
            ty + 7,
            sort_label,
            COL_TEXT_PRIMARY,
        );
        draw_line_v(buf, bw, bh, sort_x + 66, ty + 5, 18, COL_BORDER_SUBTLE);
        if self.sort_asc {
            draw_arrow_up(buf, bw, bh, sort_x + 77, ty + 14, COL_ACCENT_LIGHT);
        } else {
            draw_arrow_down(buf, bw, bh, sort_x + 77, ty + 14, COL_ACCENT_LIGHT);
        }

        // Search Box
        let s_bg = if self.focus == FocusTarget::SearchBar {
            argb(0xEE, 0x2B, 0x22, 0x47)
        } else {
            COL_BG_SURFACE
        };
        fill_rounded_rect(buf, bw, bh, search_x, ty, search_w, 28, 7, s_bg);
        stroke_rounded_rect(
            buf,
            bw,
            bh,
            search_x,
            ty,
            search_w,
            28,
            7,
            if self.focus == FocusTarget::SearchBar {
                COL_BORDER_ACCENT
            } else {
                COL_BORDER_SUBTLE
            },
        );
        if self.search_input.is_empty() {
            font::draw_str(
                buf,
                bw,
                bh,
                search_x + 10,
                ty + 7,
                b"Search...",
                COL_TEXT_MUTED,
            );
        } else {
            font::draw_str_truncated(
                buf,
                bw,
                bh,
                search_x + 10,
                ty + 7,
                self.search_input.as_bytes(),
                search_w - 30,
                COL_TEXT_PRIMARY,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                search_x + search_w - 16,
                ty + 7,
                b"x",
                COL_TEXT_MUTED,
            );
        }
    }

    fn render_protection_banner(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let by = TITLEBAR_H + TOOLBAR_H;
        let bx = SIDEBAR_W;
        let bwidth = bw - bx;
        let z = self.zone();
        let (accent, bg) = if z == ZonePolicy::KernelVirtual {
            (COL_KERNEL_CYAN, argb(0x2A, 0x38, 0xBD, 0xF8))
        } else {
            (COL_PROTECT_AMBER, argb(0x2E, 0xF5, 0x9E, 0x0B))
        };
        fill_rect(buf, bw, bh, bx, by, bwidth, BANNER_H, bg);
        draw_line_h(
            buf,
            bw,
            bh,
            bx,
            by + BANNER_H - 1,
            bwidth,
            COL_BORDER_SUBTLE,
        );
        draw_lock_glyph(buf, bw, bh, bx + 12, by + 8, accent);
        font::draw_str_truncated(
            buf,
            bw,
            bh,
            bx + 28,
            by + 6,
            z.banner_text(self.root_rw),
            bwidth - 40,
            accent,
        );
    }

    fn draw_btn(
        &self,
        buf: &mut [u32],
        bw: i32,
        bh: i32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        label: &[u8],
        active: bool,
        enabled: bool,
    ) {
        let bg = if !enabled {
            COL_BG_SURFACE_DIM
        } else if active {
            COL_BG_SELECTED
        } else {
            COL_BG_SURFACE
        };
        let border = if !enabled {
            argb(0x22, 0xA7, 0x8B, 0xFA)
        } else if active {
            COL_BORDER_ACCENT
        } else {
            COL_BORDER_SUBTLE
        };
        fill_rounded_rect(buf, bw, bh, x, y, w, h, 6, bg);
        stroke_rounded_rect(buf, bw, bh, x, y, w, h, 6, border);
        if !label.is_empty() {
            let tw = font::measure_str(label);
            let col = if enabled {
                COL_TEXT_PRIMARY
            } else {
                COL_TEXT_MUTED
            };
            font::draw_str(buf, bw, bh, x + (w - tw) / 2, y + 7, label, col);
        }
    }

    fn render_sidebar(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let top = TITLEBAR_H + TOOLBAR_H;
        font::draw_str(buf, bw, bh, 14, top + 10, b"PLACES", COL_TEXT_MUTED);

        let p_start = top + 28;
        for (i, place) in PERSONAL_PLACES.iter().enumerate() {
            let py = p_start + (i as i32) * 30;
            self.draw_sidebar_item(buf, bw, bh, py, place);
        }

        // Bottom Volume & AegisDetect Status Card
        let card_y = bh - STATUSBAR_H - 50;
        if card_y > p_start + (PERSONAL_PLACES.len() as i32) * 30 + 8 {
            fill_rounded_rect(
                buf,
                bw,
                bh,
                10,
                card_y,
                SIDEBAR_W - 20,
                42,
                8,
                COL_BG_SURFACE,
            );
            stroke_rounded_rect(
                buf,
                bw,
                bh,
                10,
                card_y,
                SIDEBAR_W - 20,
                42,
                8,
                COL_BORDER_SUBTLE,
            );
            draw_shield_glyph(
                buf,
                bw,
                bh,
                18,
                card_y + 9,
                if self.root_rw {
                    COL_WRITABLE_GREEN
                } else {
                    COL_PROTECT_AMBER
                },
            );
            font::draw_str(
                buf,
                bw,
                bh,
                32,
                card_y + 6,
                if self.root_rw {
                    b"PurpleFS: RW"
                } else {
                    b"PurpleFS: RO"
                },
                COL_TEXT_PRIMARY,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                18,
                card_y + 22,
                b"AegisDetect Active",
                COL_TEXT_MUTED,
            );
        }
    }

    fn place_path(&self, place: &SidebarPlace) -> StackStr<MAX_PATH> {
        if let Some(abs) = place.abs {
            return StackStr::from_bytes(abs);
        }
        let mut out = self.home_dir;
        if let Some(suffix) = place.suffix {
            let _ = out.push_str(suffix);
        }
        out
    }

    fn draw_sidebar_item(&self, buf: &mut [u32], bw: i32, bh: i32, py: i32, place: &SidebarPlace) {
        let p = self.place_path(place);
        let active = self.cwd.as_bytes() == p.as_bytes();
        if active {
            fill_rounded_rect_vgrad(
                buf,
                bw,
                bh,
                10,
                py,
                SIDEBAR_W - 20,
                24,
                7,
                rgb(0x8B, 0x5C, 0xF6),
                rgb(0x6D, 0x28, 0xD9),
                false,
            );
        }
        if place.protected {
            draw_lock_glyph(
                buf,
                bw,
                bh,
                18,
                py + 7,
                if active {
                    COL_TEXT_PRIMARY
                } else {
                    COL_PROTECT_AMBER
                },
            );
        } else {
            fill_rounded_rect(
                buf,
                bw,
                bh,
                19,
                py + 8,
                8,
                8,
                3,
                if active {
                    COL_TEXT_PRIMARY
                } else {
                    COL_ACCENT_LIGHT
                },
            );
        }
        font::draw_str(
            buf,
            bw,
            bh,
            34,
            py + 5,
            place.label,
            if active {
                COL_TEXT_PRIMARY
            } else {
                COL_TEXT_SECONDARY
            },
        );
    }

    fn render_files(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let (cx, cy, cw, ch) = self.content_rect();
        let max_sc = self.max_scroll();
        let usable_w = cw - if max_sc > 0 { SCROLLBAR_W } else { 0 };

        if self.view_count == 0 {
            let msg = if self.search_input.is_empty() {
                b"This folder is empty" as &[u8]
            } else {
                b"No matching files"
            };
            let tw = font::measure_str(msg);
            font::draw_str(
                buf,
                bw,
                bh,
                cx + (usable_w - tw) / 2,
                cy + ch / 2 - 8,
                msg,
                COL_TEXT_MUTED,
            );
            return;
        }

        match self.view_mode {
            ViewMode::Grid => {
                let clip_top = cy.max(0);
                let clip_bot = (cy + ch).min(bh);
                if clip_top >= clip_bot {
                    return;
                }
                let clip_h = clip_bot - clip_top;
                let vbuf =
                    &mut buf[(clip_top as usize * bw as usize)..(clip_bot as usize * bw as usize)];

                let pad = 14;
                let cell_w = 114;
                let cell_h = 108;
                let gap = 10;
                let cols = ((usable_w - pad * 2 + gap) / (cell_w + gap)).max(1);

                for vi in 0..self.view_count {
                    let col = (vi as i32) % cols;
                    let row = (vi as i32) / cols;
                    let ix = cx + pad + col * (cell_w + gap);
                    let iy = (cy + pad + row * (cell_h + gap) - self.scroll_y) - clip_top;
                    if iy + cell_h <= 0 || iy >= clip_h {
                        continue;
                    }
                    let ent = &self.entries[self.view_indices[vi]];
                    let is_sel = self.is_view_selected(vi);
                    let is_hov = self.hovered_item == Some(vi);
                    let item_path = join_path(self.cwd.as_bytes(), ent.name.as_bytes());
                    let is_cut = self.clip.op == ClipOp::Cut
                        && (0..self.clip.count)
                            .any(|ci| self.clip.items[ci].path.as_bytes() == item_path.as_bytes());

                    if is_sel {
                        fill_rounded_rect(
                            vbuf,
                            bw,
                            clip_h,
                            ix,
                            iy,
                            cell_w,
                            cell_h,
                            10,
                            COL_BG_SELECTED,
                        );
                        stroke_rounded_rect(
                            vbuf,
                            bw,
                            clip_h,
                            ix,
                            iy,
                            cell_w,
                            cell_h,
                            10,
                            COL_ACCENT_LIGHT,
                        );
                    } else if is_hov {
                        fill_rounded_rect(
                            vbuf,
                            bw,
                            clip_h,
                            ix,
                            iy,
                            cell_w,
                            cell_h,
                            10,
                            COL_BG_SURFACE_HOVER,
                        );
                        stroke_rounded_rect(
                            vbuf,
                            bw,
                            clip_h,
                            ix,
                            iy,
                            cell_w,
                            cell_h,
                            10,
                            COL_BORDER_SUBTLE,
                        );
                    }

                    let icon_x = ix + (cell_w - 48) / 2;
                    let icon_y = iy + 12;
                    if ent.is_dir {
                        draw_folder_icon(vbuf, bw, clip_h, icon_x, icon_y, 48, is_sel);
                    } else {
                        draw_file_icon(
                            vbuf,
                            bw,
                            clip_h,
                            icon_x,
                            icon_y,
                            48,
                            ent.badge_color(),
                            ent.ext_bytes(),
                        );
                    }

                    if ent.is_protected {
                        draw_lock_glyph(
                            vbuf,
                            bw,
                            clip_h,
                            ix + cell_w - 16,
                            iy + 8,
                            if is_sel {
                                COL_TEXT_PRIMARY
                            } else {
                                COL_PROTECT_AMBER
                            },
                        );
                    }

                    let name = ent.name.as_bytes();
                    let tw = font::measure_str(name).min(cell_w - 12);
                    let tx = ix + (cell_w - tw) / 2;
                    font::draw_str_truncated(
                        vbuf,
                        bw,
                        clip_h,
                        tx,
                        iy + 68,
                        name,
                        cell_w - 12,
                        if is_cut {
                            COL_TEXT_MUTED
                        } else {
                            COL_TEXT_PRIMARY
                        },
                    );

                    let sub = ent.size_label.as_bytes();
                    let sw = font::measure_str(sub);
                    font::draw_str(
                        vbuf,
                        bw,
                        clip_h,
                        ix + (cell_w - sw) / 2,
                        iy + 86,
                        sub,
                        if is_sel {
                            COL_TEXT_PRIMARY
                        } else {
                            COL_TEXT_MUTED
                        },
                    );
                }
            }
            ViewMode::List => {
                let show_perms = usable_w >= 460;
                let size_x = cx + usable_w - 82;
                let type_x = cx + usable_w - 160;
                let perms_x = cx + usable_w - 258;
                let lock_x = if show_perms {
                    perms_x - 18
                } else {
                    type_x - 18
                };
                let name_max = (lock_x - (cx + 38) - 8).max(72);

                fill_rect(
                    buf,
                    bw,
                    bh,
                    cx,
                    cy,
                    usable_w,
                    26,
                    argb(0xA0, 0x1E, 0x18, 0x33),
                );
                font::draw_str(buf, bw, bh, cx + 38, cy + 6, b"Name", COL_TEXT_MUTED);
                if show_perms {
                    font::draw_str(buf, bw, bh, perms_x, cy + 6, b"Perms", COL_TEXT_MUTED);
                }
                font::draw_str(buf, bw, bh, type_x, cy + 6, b"Type", COL_TEXT_MUTED);
                font::draw_str(buf, bw, bh, size_x, cy + 6, b"Size", COL_TEXT_MUTED);
                draw_line_h(buf, bw, bh, cx, cy + 26, usable_w, COL_BORDER_SUBTLE);

                let clip_top = (cy + 27).max(0);
                let clip_bot = (cy + ch).min(bh);
                if clip_top < clip_bot {
                    let clip_h = clip_bot - clip_top;
                    let vbuf = &mut buf
                        [(clip_top as usize * bw as usize)..(clip_bot as usize * bw as usize)];

                    let row_h = 30;
                    for vi in 0..self.view_count {
                        let ry = (cy + 28 + (vi as i32) * row_h - self.scroll_y) - clip_top;
                        if ry + row_h <= 0 || ry >= clip_h {
                            continue;
                        }
                        let ent = &self.entries[self.view_indices[vi]];
                        let is_sel = self.is_view_selected(vi);
                        let is_hov = self.hovered_item == Some(vi);

                        if is_sel {
                            fill_rounded_rect(
                                vbuf,
                                bw,
                                clip_h,
                                cx + 6,
                                ry + 1,
                                usable_w - 12,
                                row_h - 2,
                                6,
                                COL_BG_SELECTED,
                            );
                        } else if is_hov {
                            fill_rounded_rect(
                                vbuf,
                                bw,
                                clip_h,
                                cx + 6,
                                ry + 1,
                                usable_w - 12,
                                row_h - 2,
                                6,
                                COL_BG_SURFACE_HOVER,
                            );
                        } else if vi % 2 == 1 {
                            fill_rect(
                                vbuf,
                                bw,
                                clip_h,
                                cx + 6,
                                ry + 1,
                                usable_w - 12,
                                row_h - 2,
                                argb(0x28, 0xFF, 0xFF, 0xFF),
                            );
                        }

                        if ent.is_dir {
                            draw_folder_icon(vbuf, bw, clip_h, cx + 14, ry + 8, 16, is_sel);
                        } else {
                            draw_file_icon(
                                vbuf,
                                bw,
                                clip_h,
                                cx + 14,
                                ry + 7,
                                16,
                                ent.badge_color(),
                                b"",
                            );
                        }

                        font::draw_str_truncated(
                            vbuf,
                            bw,
                            clip_h,
                            cx + 38,
                            ry + 8,
                            ent.name.as_bytes(),
                            name_max,
                            COL_TEXT_PRIMARY,
                        );
                        if ent.is_protected {
                            draw_lock_glyph(vbuf, bw, clip_h, lock_x, ry + 9, COL_PROTECT_AMBER);
                        }
                        if show_perms {
                            font::draw_str(
                                vbuf,
                                bw,
                                clip_h,
                                perms_x,
                                ry + 8,
                                ent.perms.as_bytes(),
                                COL_TEXT_MUTED,
                            );
                        }
                        font::draw_str(
                            vbuf,
                            bw,
                            clip_h,
                            type_x,
                            ry + 8,
                            ent.type_label(),
                            COL_TEXT_SECONDARY,
                        );
                        font::draw_str_truncated(
                            vbuf,
                            bw,
                            clip_h,
                            size_x,
                            ry + 8,
                            ent.size_label.as_bytes(),
                            76,
                            COL_TEXT_SECONDARY,
                        );
                    }
                }
            }
        }

        // Scrollbar track & thumb when content overflows
        if max_sc > 0 {
            let sx = cx + cw - SCROLLBAR_W + 2;
            let track_h = (ch - 8).max(20);
            let total_h = self.content_total_height(cw).max(ch);
            let thumb_h = ((ch * track_h) / total_h).clamp(24, track_h);
            let thumb_y = cy + 4 + ((self.scroll_y * (track_h - thumb_h)) / max_sc.max(1));
            fill_rounded_rect(
                buf,
                bw,
                bh,
                sx,
                cy + 4,
                6,
                track_h,
                3,
                argb(0x40, 0x00, 0x00, 0x00),
            );
            fill_rounded_rect(buf, bw, bh, sx, thumb_y, 6, thumb_h, 3, COL_BORDER_ACCENT);
        }
    }

    fn render_inspector(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let ix = bw - INSPECTOR_W;
        let iy = TITLEBAR_H + TOOLBAR_H + if self.has_banner() { BANNER_H } else { 0 };
        let ih = bh - iy - STATUSBAR_H;

        fill_rect(buf, bw, bh, ix, iy, INSPECTOR_W, ih, COL_BG_SIDEBAR);
        draw_line_v(buf, bw, bh, ix, iy, ih, COL_BORDER_SUBTLE);

        if let Some(ent) = self.selected_entry() {
            if ent.is_dir {
                draw_folder_icon(buf, bw, bh, ix + (INSPECTOR_W - 48) / 2, iy + 14, 48, false);
            } else {
                draw_file_icon(
                    buf,
                    bw,
                    bh,
                    ix + (INSPECTOR_W - 48) / 2,
                    iy + 14,
                    48,
                    ent.badge_color(),
                    ent.ext_bytes(),
                );
            }
            font::draw_str_truncated(
                buf,
                bw,
                bh,
                ix + 12,
                iy + 70,
                ent.name.as_bytes(),
                INSPECTOR_W - 24,
                COL_TEXT_PRIMARY,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                ix + 12,
                iy + 90,
                ent.type_label(),
                COL_ACCENT_LIGHT,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                ix + 130,
                iy + 90,
                ent.size_label.as_bytes(),
                COL_TEXT_SECONDARY,
            );

            let (policy_lbl, policy_col): (&[u8], u32) = if ent.is_protected {
                (b"Protected (Immutable)", COL_PROTECT_AMBER)
            } else if self.zone().allows_file_write(self.root_rw) {
                (b"Writable User Item", COL_WRITABLE_GREEN)
            } else {
                (b"Read-Only Mount", COL_TEXT_SECONDARY)
            };
            if ent.is_protected {
                draw_lock_glyph(buf, bw, bh, ix + 12, iy + 112, policy_col);
                font::draw_str(buf, bw, bh, ix + 25, iy + 110, policy_lbl, policy_col);
            } else {
                font::draw_str(buf, bw, bh, ix + 12, iy + 110, policy_lbl, policy_col);
            }

            // Action Grid (2 clean rows of 3)
            let can_mod = !ent.is_protected && self.zone().allows_file_write(self.root_rw);
            let can_del =
                !ent.is_protected && (ent.is_dir || self.zone().allows_file_write(self.root_rw));
            let can_copy = !ent.is_dir
                && !self.cwd.as_bytes().starts_with(b"/dev")
                && !self.cwd.as_bytes().starts_with(b"/System/Kernel");
            let can_edit = self.selected_is_editable_text();
            let open_lbl: &[u8] = if ent.is_dir {
                b"Open"
            } else if ent.kind == EntryKind::App && self.cwd.as_bytes() == b"/System/Applications" {
                b"Launch"
            } else {
                b"Preview"
            };

            let by1 = iy + 138;
            let by2 = iy + 170;
            self.draw_btn(buf, bw, bh, ix + 12, by1, 74, 26, open_lbl, false, true);
            self.draw_btn(buf, bw, bh, ix + 92, by1, 70, 26, b"Rename", false, can_mod);
            self.draw_btn(
                buf,
                bw,
                bh,
                ix + 168,
                by1,
                66,
                26,
                b"Delete",
                false,
                can_del,
            );

            self.draw_btn(buf, bw, bh, ix + 12, by2, 74, 26, b"Copy", false, can_copy);
            self.draw_btn(buf, bw, bh, ix + 92, by2, 70, 26, b"Cut", false, can_mod);
            self.draw_btn(buf, bw, bh, ix + 168, by2, 66, 26, b"Edit", false, can_edit);

            // Preview area
            let py = by2 + 36;
            let ph = ih - (py - iy) - 10;
            if ph > 48 {
                fill_rounded_rect(
                    buf,
                    bw,
                    bh,
                    ix + 10,
                    py,
                    INSPECTOR_W - 20,
                    ph,
                    8,
                    COL_BG_SURFACE,
                );
                if self.preview_len > 0 {
                    let mut line_y = py + 8;
                    let mut pos = 0;
                    let raw = &self.preview_buf[..self.preview_len];
                    while pos < raw.len() && line_y + font::FONT_H < py + ph - 6 {
                        let start = pos;
                        while pos < raw.len() && raw[pos] != b'\n' && raw[pos] != b'\r' {
                            pos += 1;
                        }
                        font::draw_str_truncated(
                            buf,
                            bw,
                            bh,
                            ix + 18,
                            line_y,
                            &raw[start..pos],
                            INSPECTOR_W - 36,
                            COL_TEXT_SECONDARY,
                        );
                        line_y += 16;
                        while pos < raw.len() && (raw[pos] == b'\n' || raw[pos] == b'\r') {
                            pos += 1;
                        }
                    }
                } else {
                    let hint: &[u8] = if ent.is_dir {
                        b"Double-click to open"
                    } else if ent.kind == EntryKind::App {
                        b"Signed .apapplication bundle"
                    } else if ent.kind == EntryKind::Driver {
                        b"Signed .apdrv kernel driver"
                    } else {
                        b"No text preview available"
                    };
                    font::draw_str_truncated(
                        buf,
                        bw,
                        bh,
                        ix + 18,
                        py + 14,
                        hint,
                        INSPECTOR_W - 36,
                        COL_TEXT_MUTED,
                    );
                }
            }
        } else {
            font::draw_str(
                buf,
                bw,
                bh,
                ix + 24,
                iy + 24,
                b"Inspector",
                COL_TEXT_PRIMARY,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                ix + 24,
                iy + 48,
                b"Select any file or",
                COL_TEXT_MUTED,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                ix + 24,
                iy + 66,
                b"folder to view info,",
                COL_TEXT_MUTED,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                ix + 24,
                iy + 84,
                b"security policy &",
                COL_TEXT_MUTED,
            );
            font::draw_str(
                buf,
                bw,
                bh,
                ix + 24,
                iy + 102,
                b"live text preview.",
                COL_TEXT_MUTED,
            );
        }
    }

    fn render_statusbar(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let sy = bh - STATUSBAR_H + 6;
        let mut count_str = StackStr::<24>::new();
        fs::push_u64(&mut count_str, self.view_count as u64);
        let _ = count_str.push_str(b" items");
        font::draw_str(
            buf,
            bw,
            bh,
            12,
            sy,
            count_str.as_bytes(),
            COL_TEXT_SECONDARY,
        );

        let mut msg_x = 94;
        if !self.clip.is_empty() {
            let mut clip = StackStr::<48>::new();
            let _ = clip.push_str(if self.clip.op == ClipOp::Copy {
                b"Copied: "
            } else {
                b"Cut: "
            });
            if self.clip.count > 1 {
                crate::fs::push_u64(&mut clip, self.clip.count as u64);
                let _ = clip.push_str(b" items");
            } else {
                let _ = clip.push_str(self.clip.items[0].name.as_bytes());
            }
            font::draw_str_truncated(buf, bw, bh, 92, sy, clip.as_bytes(), 160, COL_ACCENT_LIGHT);
            msg_x = 260;
        }

        let tone_col = match self.status_tone {
            StatusTone::Info => COL_TEXT_MUTED,
            StatusTone::Ok => COL_WRITABLE_GREEN,
            StatusTone::Warn => COL_PROTECT_AMBER,
            StatusTone::Err => COL_PROTECT_RED,
        };
        let st = self.status_msg.as_bytes();
        let sw = font::measure_str(st);
        let max_w = (bw - msg_x - 14).max(80);
        let draw_x = if sw <= max_w { bw - sw - 12 } else { msg_x };
        font::draw_str_truncated(buf, bw, bh, draw_x, sy, st, max_w, tone_col);
    }

    fn render_context_menu(&self, buf: &mut [u32], bw: i32, bh: i32) {
        let z = self.zone();
        let can_write = z.allows_file_write(self.root_rw);
        let can_mod_sel =
            !self.selected_is_protected() && !self.selected_is_user_app() && can_write;
        let can_del_sel = !self.selected_is_protected()
            && !self.selected_is_user_app()
            && self.selected_entry().is_some_and(|e| e.is_dir || can_write);

        let is_tar = self
            .selected_entry()
            .is_some_and(|entry| !entry.is_dir && entry.ext_bytes().eq_ignore_ascii_case(b"tar"));
        let is_app_bundle = self.selected_entry().is_some_and(|entry| {
            !entry.is_dir && entry.ext_bytes().eq_ignore_ascii_case(b"apapplication")
        });
        let selected_user_app = is_app_bundle && self.cwd.as_bytes().ends_with(b"/Applications");
        let paste_into_dir = self.selected_count() == 1 && self.selected_entry().is_some_and(|e| e.is_dir);
        let items: [(&[u8], bool, bool); 14] = [
            (b"Open / Launch", self.selected.is_some(), false),
            (b"Edit Note", self.selected_is_editable_text(), false),
            (b"Rename", can_mod_sel, false),
            (
                b"Copy",
                self.selected.is_some() && !self.selected_entry().is_some_and(|e| e.is_dir),
                false,
            ),
            (b"Cut", can_mod_sel, false),
            (
                if paste_into_dir { b"Paste Into Folder" } else { b"Paste" },
                can_write && !self.clip.is_empty(),
                false,
            ),
            (
                b"Duplicate",
                can_write && self.selected.is_some() && !self.selected_entry().is_some_and(|e| e.is_dir),
                false,
            ),
            (
                b"Move to New Folder",
                z.allows_dir_create() && can_mod_sel && self.selected_count() > 0,
                false,
            ),
            (b"Move to Trash", can_del_sel, false),
            (b"Delete Permanently", can_del_sel, true),
            (b"Undo Last Op", self.undo.can_undo(), false),
            (b"New Folder", z.allows_dir_create(), false),
            (b"New File", can_write, false),
            (
                if selected_user_app {
                    b"Remove App"
                } else if is_app_bundle {
                    b"Install App"
                } else {
                    b"Extract TAR Here"
                },
                ((is_tar || is_app_bundle) && can_write && !self.selected_is_protected()),
                false,
            ),
        ];

        let mw = 180;
        let item_h = 26;
        let mh = (items.len() as i32) * item_h + 12;
        fill_rounded_rect(
            buf,
            bw,
            bh,
            self.ctx_x,
            self.ctx_y,
            mw,
            mh,
            8,
            argb(0xF5, 0x22, 0x1B, 0x38),
        );
        stroke_rounded_rect(
            buf,
            bw,
            bh,
            self.ctx_x,
            self.ctx_y,
            mw,
            mh,
            8,
            COL_BORDER_ACCENT,
        );

        for (i, (label, enabled, danger)) in items.iter().enumerate() {
            let iy = self.ctx_y + 6 + (i as i32) * item_h;
            if *enabled
                && self.mouse_x >= self.ctx_x
                && self.mouse_x <= self.ctx_x + mw
                && self.mouse_y >= iy
                && self.mouse_y < iy + item_h
            {
                fill_rounded_rect(
                    buf,
                    bw,
                    bh,
                    self.ctx_x + 4,
                    iy,
                    mw - 8,
                    item_h,
                    5,
                    COL_BG_SELECTED,
                );
            }
            let col = if !*enabled {
                COL_TEXT_MUTED
            } else if *danger {
                COL_PROTECT_RED
            } else {
                COL_TEXT_PRIMARY
            };
            font::draw_str(buf, bw, bh, self.ctx_x + 14, iy + 6, label, col);
        }
    }

    fn render_modal(&self, buf: &mut [u32], bw: i32, bh: i32) {
        fill_rect(buf, bw, bh, 0, 0, bw, bh, argb(0x90, 0x09, 0x06, 0x12));
        let (mw, mh) = if self.modal == ModalKind::EditNote {
            (440, 178)
        } else {
            (380, 158)
        };
        let mx = (bw - mw) / 2;
        let my = (bh - mh) / 2;

        fill_rounded_rect(
            buf,
            bw,
            bh,
            mx,
            my,
            mw,
            mh,
            12,
            argb(0xF8, 0x22, 0x1B, 0x38),
        );
        stroke_rounded_rect(buf, bw, bh, mx, my, mw, mh, 12, COL_BORDER_ACCENT);

        let title: &[u8] = match self.modal {
            ModalKind::NewFolder => b"Create New Folder",
            ModalKind::NewFile => b"Create New File",
            ModalKind::Rename => b"Rename Item",
            ModalKind::EditNote => b"Edit Text Content",
            ModalKind::MoveToNewFolder => b"Move Selection to New Folder",
            ModalKind::ConfirmDelete => b"Confirm Permanent Delete",
            ModalKind::None => b"",
        };
        font::draw_str(buf, bw, bh, mx + 18, my + 16, title, COL_TEXT_PRIMARY);

        if self.modal == ModalKind::ConfirmDelete {
            if let Some(ent) = self.selected_entry() {
                font::draw_str_truncated(
                    buf,
                    bw,
                    bh,
                    mx + 18,
                    my + 52,
                    ent.name.as_bytes(),
                    mw - 36,
                    COL_ACCENT_LIGHT,
                );
            }
            font::draw_str(
                buf,
                bw,
                bh,
                mx + 18,
                my + 76,
                b"This action permanently removes the item.",
                COL_TEXT_SECONDARY,
            );
            self.draw_btn(
                buf,
                bw,
                bh,
                mx + mw - 184,
                my + mh - 42,
                80,
                28,
                b"Cancel",
                false,
                true,
            );
            fill_rounded_rect(
                buf,
                bw,
                bh,
                mx + mw - 96,
                my + mh - 42,
                80,
                28,
                6,
                rgb(0xE1, 0x1D, 0x48),
            );
            font::draw_str(
                buf,
                bw,
                bh,
                mx + mw - 78,
                my + mh - 35,
                b"Delete",
                COL_TEXT_PRIMARY,
            );
        } else {
            if self.modal == ModalKind::EditNote {
                if let Some(ent) = self.selected_entry() {
                    font::draw_str_truncated(
                        buf,
                        bw,
                        bh,
                        mx + 18,
                        my + 40,
                        ent.name.as_bytes(),
                        mw - 36,
                        COL_ACCENT_LIGHT,
                    );
                }
            }
            let box_y = if self.modal == ModalKind::EditNote {
                my + 64
            } else {
                my + 52
            };
            fill_rounded_rect(buf, bw, bh, mx + 18, box_y, mw - 36, 34, 7, COL_BG_CANVAS);
            stroke_rounded_rect(
                buf,
                bw,
                bh,
                mx + 18,
                box_y,
                mw - 36,
                34,
                7,
                COL_BORDER_ACCENT,
            );
            font::draw_str_truncated(
                buf,
                bw,
                bh,
                mx + 28,
                box_y + 10,
                self.modal_input.as_bytes(),
                mw - 56,
                COL_TEXT_PRIMARY,
            );
            self.draw_btn(
                buf,
                bw,
                bh,
                mx + mw - 184,
                my + mh - 42,
                80,
                28,
                b"Cancel",
                false,
                true,
            );
            self.draw_btn(
                buf,
                bw,
                bh,
                mx + mw - 96,
                my + mh - 42,
                80,
                28,
                b"Confirm",
                true,
                true,
            );
        }
    }
}

#[inline]
fn dist_sq(x0: i32, y0: i32, x1: i32, y1: i32) -> i32 {
    let dx = x0 - x1;
    let dy = y0 - y1;
    dx * dx + dy * dy
}

fn cmp_ci(a: &[u8], b: &[u8]) -> core::cmp::Ordering {
    let n = a.len().min(b.len());
    for i in 0..n {
        let ca = fs::to_lower(a[i]);
        let cb = fs::to_lower(b[i]);
        if ca != cb {
            return ca.cmp(&cb);
        }
    }
    a.len().cmp(&b.len())
}
