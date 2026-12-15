//! Built-in Debugger panel (DEV-OS desktop): live kernel task list
//! with select + Kill/Suspend/Resume, a watchpoint filter, and the
//! kernel event tail. Opened from the top-bar Debug button. All data
//! is snapshotted under the scheduler lock and released before any
//! drawing (no lock-order coupling with the compositor lock beyond
//! the order already used by the TaskManager panel).

use super::cursor::Cursor;
use super::desktop::{clipped_text, text, tile, COLOR_TEXT_MUTED, COLOR_TEXT_PRIMARY};
use super::surface::{Rect, Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbgMsg {
    None,
    Killed,
    Suspended,
    Resumed,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DebuggerState {
    pub filter: [u8; 24],
    pub filter_len: u8,
    pub selected: u32,
    pub msg: DbgMsg,
}

impl DebuggerState {
    pub const NEW: Self = Self {
        filter: [0; 24],
        filter_len: 0,
        selected: 0,
        msg: DbgMsg::None,
    };

    pub fn filter_str(&self) -> &str {
        core::str::from_utf8(&self.filter[..self.filter_len as usize]).unwrap_or("")
    }

    pub fn push_byte(&mut self, b: u8) {
        if (self.filter_len as usize) < self.filter.len() {
            self.filter[self.filter_len as usize] = b;
            self.filter_len += 1;
        }
    }

    pub fn backspace(&mut self) {
        if self.filter_len > 0 {
            self.filter_len -= 1;
            self.filter[self.filter_len as usize] = 0;
        }
    }

    pub fn clear_filter(&mut self) {
        self.filter = [0; 24];
        self.filter_len = 0;
    }
}

#[derive(Clone, Copy)]
pub struct TaskRow {
    pub id: u32,
    pub name: [u8; 16],
    pub name_len: u8,
    pub state: u8,
    pub priority: u8,
    pub last_cpu: u32,
    pub time_slice: u32,
    pub ticks_remaining: u32,
    pub affinity: u64,
}

impl TaskRow {
    const EMPTY: Self = Self {
        id: 0,
        name: [0; 16],
        name_len: 0,
        state: 6,
        priority: 0,
        last_cpu: 0,
        time_slice: 0,
        ticks_remaining: 0,
        affinity: 0,
    };

    pub fn name_str(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("")
    }
}

pub const TASK_ROW_TOP: i32 = 84;
pub const TASK_ROW_H: i32 = 24;
pub const MAX_VISIBLE_TASKS: usize = 8;

pub fn task_row_rect(area: Rect, index: usize) -> Rect {
    Rect::new(
        area.x + 14,
        area.y + TASK_ROW_TOP + index as i32 * TASK_ROW_H,
        area.w - 28,
        (TASK_ROW_H - 4) as usize,
    )
}

/// [Kill, Suspend, Resume] button rects (bottom area of the panel).
pub fn dbg_button_rects(area: Rect) -> [Rect; 3] {
    let y = area.bottom() - 178;
    [
        Rect::new(area.x + 14, y, 96, 30),
        Rect::new(area.x + 118, y, 110, 30),
        Rect::new(area.x + 236, y, 110, 30),
    ]
}

pub fn snapshot_tasks() -> ([TaskRow; 16], usize) {
    use crate::kernel::task::TaskState;
    let mut out = [TaskRow::EMPTY; 16];
    let mut count = 0usize;
    let s = crate::kernel::task::SCHED.lock();
    for t in s.tasks.iter() {
        if t.state == TaskState::Unused || count >= out.len() {
            continue;
        }
        let name_len = t
            .name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(t.name.len())
            .min(16);
        let mut name = [0u8; 16];
        name[..name_len].copy_from_slice(&t.name[..name_len]);
        out[count] = TaskRow {
            id: t.id,
            name,
            name_len: name_len as u8,
            state: match t.state {
                TaskState::Running => 0,
                TaskState::Ready => 1,
                TaskState::Sleeping => 2,
                TaskState::Blocked => 3,
                TaskState::Stopped => 4,
                TaskState::Terminated => 5,
                TaskState::Unused => 6,
            },
            priority: t.priority.as_u32().min(255) as u8,
            last_cpu: t.last_cpu,
            time_slice: t.time_slice_ticks,
            ticks_remaining: t.ticks_remaining,
            affinity: t.cpu_affinity,
        };
        count += 1;
    }
    (out, count)
}

pub fn state_label(state: u8) -> &'static str {
    match state {
        0 => "RUNNING",
        1 => "READY",
        2 => "SLEEPING",
        3 => "BLOCKED",
        4 => "STOPPED",
        5 => "TERMINATED",
        _ => "UNUSED",
    }
}

fn push_str(buf: &mut [u8; 72], pos: &mut usize, s: &str) {
    for b in s.bytes() {
        if *pos < buf.len() {
            buf[*pos] = b;
            *pos += 1;
        }
    }
}

fn push_u32(buf: &mut [u8; 72], pos: &mut usize, mut v: u32) {
    let mut tmp = [0u8; 10];
    let mut n = 0;
    if v == 0 {
        tmp[n] = b'0';
        n += 1;
    }
    while v > 0 {
        tmp[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    for i in (0..n).rev() {
        if *pos < buf.len() {
            buf[*pos] = tmp[i];
            *pos += 1;
        }
    }
}

fn line_str(buf: &[u8; 72], pos: usize) -> &str {
    core::str::from_utf8(&buf[..pos]).unwrap_or("")
}

pub fn render_debugger(target: &mut Surface, area: Rect, state: DebuggerState, cursor: &Cursor) {
    let hover = |rect: Rect| rect.contains(cursor.x, cursor.y);
    text(target, area.x + 16, area.y + 14, "Debugger", COLOR_TEXT_PRIMARY, true);
    text(
        target,
        area.x + 16,
        area.y + 38,
        "Kernel tasks & events - dev build only",
        COLOR_TEXT_MUTED,
        false,
    );
    text(target, area.x + 16, area.y + 62, "TASKS", COLOR_TEXT_MUTED, true);

    let (tasks, count) = snapshot_tasks();
    let visible = count.min(MAX_VISIBLE_TASKS);
    if visible == 0 {
        text(target, area.x + 16, area.y + TASK_ROW_TOP + 6, "no tasks", COLOR_TEXT_MUTED, false);
    }
    let mut selected_row: Option<TaskRow> = None;
    for (i, row) in tasks[..visible].iter().enumerate() {
        let rect = task_row_rect(area, i);
        let is_sel = state.selected != 0 && row.id == state.selected;
        if is_sel {
            selected_row = Some(*row);
        }
        tile(
            target,
            rect,
            hover(rect),
            if is_sel { 0xFF3B2A6B } else { 0xFF261B36 },
        );
        let mut buf = [0u8; 72];
        let mut pos = 0usize;
        push_u32(&mut buf, &mut pos, row.id);
        push_str(&mut buf, &mut pos, "  ");
        push_str(&mut buf, &mut pos, row.name_str());
        push_str(&mut buf, &mut pos, "  ");
        push_str(&mut buf, &mut pos, state_label(row.state));
        push_str(&mut buf, &mut pos, "  prio ");
        push_u32(&mut buf, &mut pos, row.priority as u32);
        push_str(&mut buf, &mut pos, "  cpu");
        push_u32(&mut buf, &mut pos, row.last_cpu);
        clipped_text(
            target,
            rect.x + 10,
            rect.y + 5,
            rect.w - 20,
            line_str(&buf, pos),
            crate::drivers::font::FontWeight::Regular,
        );
    }
    if count > visible {
        text(
            target,
            area.x + 16,
            area.y + TASK_ROW_TOP + visible as i32 * TASK_ROW_H,
            "(more tasks running — list truncated)",
            COLOR_TEXT_MUTED,
            false,
        );
    }

    // Selected-task details line.
    let detail_y = area.bottom() - 208;
    match selected_row {
        Some(row) => {
            let mut buf = [0u8; 72];
            let mut pos = 0usize;
            push_str(&mut buf, &mut pos, "selected #");
            push_u32(&mut buf, &mut pos, row.id);
            push_str(&mut buf, &mut pos, " ");
            push_str(&mut buf, &mut pos, row.name_str());
            push_str(&mut buf, &mut pos, "  slice ");
            push_u32(&mut buf, &mut pos, row.ticks_remaining);
            push_str(&mut buf, &mut pos, "/");
            push_u32(&mut buf, &mut pos, row.time_slice);
            push_str(&mut buf, &mut pos, "  aff ");
            push_u32(&mut buf, &mut pos, row.affinity.min(0xFFFF) as u32);
            clipped_text(
                target,
                area.x + 16,
                detail_y,
                area.w - 24,
                line_str(&buf, pos),
                crate::drivers::font::FontWeight::Regular,
            );
        }
        None => {
            text(
                target,
                area.x + 16,
                detail_y,
                "select a task above",
                COLOR_TEXT_MUTED,
                false,
            );
        }
    }

    // Action buttons.
    let buttons = dbg_button_rects(area);
    for (rect, label) in buttons.iter().zip(["Kill", "Suspend", "Resume"]) {
        tile(target, *rect, hover(*rect), 0xFF261B36);
        text(target, rect.x + 12, rect.y + 8, label, COLOR_TEXT_PRIMARY, true);
    }
    let (msg_text, msg_color) = match state.msg {
        DbgMsg::None => ("", COLOR_TEXT_MUTED),
        DbgMsg::Killed => ("killed", 0xFF34D399),
        DbgMsg::Suspended => ("suspended", 0xFF38BDF8),
        DbgMsg::Resumed => ("resumed", 0xFF38BDF8),
        DbgMsg::Denied => ("denied", 0xFFF59E0B),
    };
    if !msg_text.is_empty() {
        text(target, area.x + 356, area.bottom() - 170, msg_text, msg_color, true);
    }

    // Watchpoint filter + kernel event tail.
    let filter_y = area.bottom() - 140;
    let filter = state.filter_str();
    if filter.is_empty() {
        text(
            target,
            area.x + 16,
            filter_y,
            "watch: (type to filter events)",
            COLOR_TEXT_MUTED,
            false,
        );
    } else {
        let mut buf = [0u8; 72];
        let mut pos = 0usize;
        push_str(&mut buf, &mut pos, "watch: ");
        push_str(&mut buf, &mut pos, filter);
        push_str(&mut buf, &mut pos, "_");
        clipped_text(
            target,
            area.x + 16,
            filter_y,
            area.w - 24,
            line_str(&buf, pos),
            crate::drivers::font::FontWeight::Regular,
        );
    }
    text(target, area.x + 16, filter_y + 24, "EVENTS", COLOR_TEXT_MUTED, true);
    use crate::kernel::events::{self, KernelEvent};
    let latest = events::latest_seq();
    let start = latest.saturating_sub(31);
    let mut evbuf = [KernelEvent::EMPTY; 32];
    let n = events::poll_since(start, events::EVENT_ALL, &mut evbuf);
    let mut shown = 0usize;
    // Last 5 matching events (iterate newest-first).
    for ev in evbuf[..n].iter().rev() {
        if shown >= 5 {
            break;
        }
        let label = ev.label_str();
        let kind = events::kind_name(ev.kind);
        if !filter.is_empty() && !label.contains(filter) && !kind.contains(filter) {
            continue;
        }
        let mut buf = [0u8; 72];
        let mut pos = 0usize;
        push_str(&mut buf, &mut pos, "#");
        push_u32(&mut buf, &mut pos, ev.seq.min(0xFFFF_FFFF) as u32);
        push_str(&mut buf, &mut pos, " ");
        push_str(&mut buf, &mut pos, kind);
        push_str(&mut buf, &mut pos, " pid=");
        push_u32(&mut buf, &mut pos, ev.pid);
        push_str(&mut buf, &mut pos, " ");
        push_str(&mut buf, &mut pos, label);
        clipped_text(
            target,
            area.x + 16,
            filter_y + 48 + shown as i32 * 18,
            area.w - 24,
            line_str(&buf, pos),
            crate::drivers::font::FontWeight::Regular,
        );
        shown += 1;
    }
    if shown == 0 {
        text(
            target,
            area.x + 16,
            filter_y + 48,
            "(no matching events)",
            COLOR_TEXT_MUTED,
            false,
        );
    }
}
