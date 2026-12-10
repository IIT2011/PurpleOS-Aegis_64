//! Dolphin-inspired file operations engine for Purple Files (`no_std`, zero-heap).
//! Provides multi-item clipboard, collision auto-rename, extension-preserving duplicate,
//! Trash with restore metadata, Undo batch stack, rename validation, and DND guards.

use crate::fs::{
    self, classify_zone, contains_ci, copy_item, delete_item, join_path, mkdir, rename_or_move,
    FileEntry, StackStr, MAX_ENTRIES, MAX_PATH,
};

pub const MAX_CLIP_ITEMS: usize = 32;
pub const MAX_UNDO_RECORDS: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClipOp {
    None,
    Copy,
    Cut,
}

#[derive(Clone, Copy)]
pub struct ClipItem {
    pub path: StackStr<MAX_PATH>,
    pub name: StackStr<64>,
    pub is_dir: bool,
}

impl ClipItem {
    pub const fn empty() -> Self {
        Self {
            path: StackStr::new(),
            name: StackStr::new(),
            is_dir: false,
        }
    }
}

pub struct ClipboardBatch {
    pub op: ClipOp,
    pub items: [ClipItem; MAX_CLIP_ITEMS],
    pub count: usize,
}

impl ClipboardBatch {
    pub const fn new() -> Self {
        Self {
            op: ClipOp::None,
            items: [ClipItem::empty(); MAX_CLIP_ITEMS],
            count: 0,
        }
    }

    pub fn clear(&mut self) {
        self.op = ClipOp::None;
        self.count = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.op == ClipOp::None || self.count == 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UndoKind {
    None,
    Move,
    Copy,
    Rename,
    Mkdir,
    CreateFile,
    Trash,
}

#[derive(Clone, Copy)]
pub struct UndoRecord {
    pub kind: UndoKind,
    pub batch_id: u32,
    pub src: StackStr<MAX_PATH>,
    pub dst: StackStr<MAX_PATH>,
    pub is_dir: bool,
}

impl UndoRecord {
    pub const fn empty() -> Self {
        Self {
            kind: UndoKind::None,
            batch_id: 0,
            src: StackStr::new(),
            dst: StackStr::new(),
            is_dir: false,
        }
    }
}

pub struct UndoManager {
    records: [UndoRecord; MAX_UNDO_RECORDS],
    head: usize,
    len: usize,
    next_batch_id: u32,
}

impl UndoManager {
    pub const fn new() -> Self {
        Self {
            records: [UndoRecord::empty(); MAX_UNDO_RECORDS],
            head: 0,
            len: 0,
            next_batch_id: 1,
        }
    }

    pub fn begin_batch(&mut self) -> u32 {
        let id = self.next_batch_id;
        self.next_batch_id = self.next_batch_id.wrapping_add(1).max(1);
        id
    }

    pub fn push(&mut self, rec: UndoRecord) {
        self.records[self.head] = rec;
        self.head = (self.head + 1) % MAX_UNDO_RECORDS;
        if self.len < MAX_UNDO_RECORDS {
            self.len += 1;
        }
    }

    pub fn can_undo(&self) -> bool {
        self.len > 0
    }

    pub fn undo_last_batch(&mut self) -> Result<(usize, StackStr<MAX_PATH>), StackStr<96>> {
        if self.len == 0 {
            return Err(StackStr::from_bytes(b"Nothing to undo"));
        }
        let top_idx = (self.head + MAX_UNDO_RECORDS - 1) % MAX_UNDO_RECORDS;
        let target_batch = self.records[top_idx].batch_id;
        let mut undone = 0usize;
        let mut focus_path = StackStr::<MAX_PATH>::new();

        while self.len > 0 {
            let idx = (self.head + MAX_UNDO_RECORDS - 1) % MAX_UNDO_RECORDS;
            let rec = self.records[idx];
            if rec.batch_id != target_batch {
                break;
            }
            self.head = idx;
            self.len -= 1;
            self.records[idx] = UndoRecord::empty();

            let res = match rec.kind {
                UndoKind::Move | UndoKind::Rename | UndoKind::Trash => {
                    focus_path = rec.src;
                    rename_or_move(rec.dst.as_bytes(), rec.src.as_bytes())
                }
                UndoKind::Copy | UndoKind::Mkdir | UndoKind::CreateFile => {
                    delete_item(rec.dst.as_bytes(), rec.is_dir)
                }
                UndoKind::None => Ok(()),
            };
            res?;
            undone += 1;
        }

        Ok((undone, focus_path))
    }
}

/// Returns `true` if `dst` is equal to `src` or is a descendant path inside `src`.
/// Mirrors Dolphin's `DragAndDropHelper::urlListMatchesUrl` self/descendant guard.
pub fn is_self_or_descendant(src: &[u8], dst: &[u8]) -> bool {
    let s = trim_trailing_slash(src);
    let d = trim_trailing_slash(dst);
    if s == d {
        return true;
    }
    d.len() > s.len() && d.starts_with(s) && d[s.len()] == b'/'
}

fn trim_trailing_slash(p: &[u8]) -> &[u8] {
    if p.len() > 1 && p.ends_with(b"/") {
        &p[..p.len() - 1]
    } else {
        p
    }
}

/// Splits `name` into `(stem, ext_with_dot)`, preserving original extension casing.
/// Directories and dotfiles without a second dot have an empty extension.
pub fn split_name_ext(name: &[u8], is_dir: bool) -> (&[u8], &[u8]) {
    if is_dir {
        return (name, b"");
    }
    if let Some(dot) = name.iter().rposition(|&b| b == b'.') {
        if dot > 0 && dot + 1 < name.len() {
            return (&name[..dot], &name[dot..]);
        }
    }
    (name, b"")
}

/// Formats `<stem> copy<ext>` or `<stem> copy <n><ext>` into a 64-byte `StackStr`.
pub fn build_copy_name(name: &[u8], is_dir: bool, copy_index: usize) -> StackStr<64> {
    let (stem, ext) = split_name_ext(name, is_dir);
    let mut out = StackStr::<64>::new();
    let _ = out.push_str(stem);
    let _ = out.push_str(b" copy");
    if copy_index > 1 {
        let _ = out.push_byte(b' ');
        fs::push_u64(&mut out, copy_index as u64);
    }
    let _ = out.push_str(ext);
    out
}

/// Finds a non-colliding destination path in `dest_dir` for `name` (KIO `setAutoRename` style).
pub fn unique_dest_path(dest_dir: &[u8], name: &[u8], is_dir: bool) -> StackStr<MAX_PATH> {
    let direct = join_path(dest_dir, name);
    if !fs::path_exists(direct.as_bytes()) {
        return direct;
    }
    for attempt in 1..=32 {
        let candidate_name = build_copy_name(name, is_dir, attempt);
        let candidate = join_path(dest_dir, candidate_name.as_bytes());
        if !fs::path_exists(candidate.as_bytes()) {
            return candidate;
        }
    }
    direct
}

/// Validates a new filename per Dolphin's `slotRoleEditingFinished` rules.
pub fn validate_rename(old_name: &[u8], new_name: &[u8]) -> Result<Option<&'static [u8]>, &'static [u8]> {
    if new_name.is_empty() {
        return Err(b"Name cannot be empty");
    }
    if new_name == b"." || new_name == b".." {
        return Err(b"'.' and '..' are reserved names");
    }
    if new_name.contains(&b'/') || new_name.contains(&0) {
        return Err(b"Name cannot contain '/' or NUL");
    }
    if new_name == old_name {
        return Err(b"Name unchanged");
    }
    let was_hidden = old_name.starts_with(b".");
    let now_hidden = new_name.starts_with(b".");
    if !was_hidden && now_hidden {
        return Ok(Some(b"Renamed item is now hidden (starts with '.')"));
    }
    Ok(None)
}

/// Returns `true` if `target` can accept dropped items (Dolphin `DragAndDropHelper::supportsDropping`).
pub fn supports_dropping(cwd: &[u8], target: &FileEntry, root_rw: bool) -> bool {
    if !target.is_dir || target.is_protected {
        return false;
    }
    let dir_path = join_path(cwd, target.name.as_bytes());
    classify_zone(dir_path.as_bytes()).allows_file_write(root_rw)
}

/// Resolves and ensures the active Trash directory for the current zone.
pub fn ensure_trash_dir(cwd: &[u8], home_dir: &[u8], root_rw: bool) -> Result<StackStr<MAX_PATH>, StackStr<96>> {
    let trash_dir = if cwd.starts_with(b"/tmp") || !root_rw {
        StackStr::from_bytes(b"/tmp/.PurpleTrash")
    } else {
        join_path(home_dir, b".Trash")
    };
    if !fs::path_exists(trash_dir.as_bytes()) {
        if trash_dir.as_bytes().starts_with(b"/tmp") {
            let mut cmd = StackStr::<240>::new();
            let _ = cmd.push_str(b"mkdir ");
            let _ = cmd.push_str(trash_dir.as_bytes());
            let mut out = [0u8; 4096];
            let _ = fs::run_shell(cmd.as_bytes(), &mut out);
        } else {
            let _ = mkdir(home_dir, b".Trash");
        }
    }
    Ok(trash_dir)
}

/// Moves `src` into Trash and records an `UndoKind::Trash` entry for `Ctrl+Z` restore.
pub fn trash_item(
    src: &[u8],
    name: &[u8],
    is_dir: bool,
    cwd: &[u8],
    home_dir: &[u8],
    root_rw: bool,
    undo: &mut UndoManager,
    batch_id: u32,
) -> Result<(), StackStr<96>> {
    let trash_dir = ensure_trash_dir(cwd, home_dir, root_rw)?;
    let dst = unique_dest_path(trash_dir.as_bytes(), name, is_dir);
    rename_or_move(src, dst.as_bytes())?;
    undo.push(UndoRecord {
        kind: UndoKind::Trash,
        batch_id,
        src: StackStr::from_bytes(src),
        dst,
        is_dir,
    });
    Ok(())
}

/// Duplicates `src` in `cwd` using Dolphin's `<stem> copy.<ext>` auto-incrementing naming.
pub fn duplicate_item(
    cwd: &[u8],
    entry: &FileEntry,
    undo: &mut UndoManager,
    batch_id: u32,
) -> Result<StackStr<64>, StackStr<96>> {
    if entry.is_dir {
        return Err(StackStr::from_bytes(b"Directory duplication is not supported"));
    }
    let src = join_path(cwd, entry.name.as_bytes());
    let dst = unique_dest_path(cwd, entry.name.as_bytes(), entry.is_dir);
    copy_item(src.as_bytes(), dst.as_bytes(), entry.is_dir)?;
    undo.push(UndoRecord {
        kind: UndoKind::Copy,
        batch_id,
        src,
        dst,
        is_dir: entry.is_dir,
    });
    let base = dst
        .as_bytes()
        .rsplit(|&b| b == b'/')
        .next()
        .unwrap_or(entry.name.as_bytes());
    Ok(StackStr::from_bytes(base))
}

/// Filters a multi-selection down to top-level paths (Dolphin `simplifiedSelectedUrls`),
/// skipping any item whose ancestor directory is also selected.
pub fn collect_simplified_selection(
    cwd: &[u8],
    entries: &[FileEntry; MAX_ENTRIES],
    view_indices: &[usize; MAX_ENTRIES],
    view_count: usize,
    selected_multi: &[bool; MAX_ENTRIES],
    out: &mut [ClipItem; MAX_CLIP_ITEMS],
) -> usize {
    let mut raw = [ClipItem::empty(); MAX_CLIP_ITEMS];
    let mut raw_count = 0usize;
    for vi in 0..view_count {
        if !selected_multi[vi] {
            continue;
        }
        if raw_count >= MAX_CLIP_ITEMS {
            break;
        }
        let ent = &entries[view_indices[vi]];
        raw[raw_count] = ClipItem {
            path: join_path(cwd, ent.name.as_bytes()),
            name: ent.name,
            is_dir: ent.is_dir,
        };
        raw_count += 1;
    }

    let mut out_count = 0usize;
    for i in 0..raw_count {
        let cand = raw[i].path.as_bytes();
        let covered_by_parent = (0..raw_count).any(|j| {
            i != j
                && raw[j].is_dir
                && cand.len() > raw[j].path.len
                && cand.starts_with(raw[j].path.as_bytes())
                && cand[raw[j].path.len] == b'/'
        });
        if !covered_by_parent {
            out[out_count] = raw[i];
            out_count += 1;
        }
    }
    out_count
}

#[allow(dead_code)]
pub fn contains_name_ci(a: &[u8], b: &[u8]) -> bool {
    contains_ci(a, b)
}
