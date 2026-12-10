//! Purple Monitor UI — Sleek real-time System Monitor & Task Manager with fluid animations.

use crate::abi::{
    getpid, monitor_snapshot, task_control, MonitorSnapshot, MonitorTaskEntry, BTN_LEFT,
};
use crate::blur::{blit_frosted_backdrop, draw_frosted_card, BlurEngine};
use crate::font;
use crate::gfx::{
    approach_i32, argb, draw_area_chart, draw_line_h, draw_line_v, draw_mac_window_buttons_right,
    draw_radial_gauge, fill_circle, fill_rounded_rect, fill_rounded_rect_vgrad, rgb,
    stroke_rounded_rect, with_alpha,
};

const TITLEBAR_H: i32 = 46;
const SIDEBAR_W: i32 = 188;
const STATUSBAR_H: i32 = 26;
const HIST_LEN: usize = 60;

const COL_TEXT: u32 = rgb(0xF5, 0xF3, 0xFF);
const COL_SUB: u32 = rgb(0xBD, 0xB2, 0xDE);
const COL_MUTED: u32 = rgb(0x88, 0x7D, 0xAE);
const COL_BORDER: u32 = argb(0x48, 0xA7, 0x8B, 0xFA);
const COL_CARD: u32 = argb(0xB4, 0x18, 0x12, 0x2C);
const COL_SURFACE: u32 = argb(0xCF, 0x25, 0x1D, 0x42);

const COL_SKY: u32 = rgb(0x38, 0xBD, 0xF8);
const COL_PURPLE: u32 = rgb(0xA8, 0x55, 0xF7);
const COL_EMERALD: u32 = rgb(0x34, 0xD3, 0x99);
const COL_AMBER: u32 = rgb(0xFB, 0xBF, 0x24);
const COL_ROSE: u32 = rgb(0xFB, 0x71, 0x85);

const TABS: [(&[u8], u32); 4] = [
    (b"Overview", COL_SKY),
    (b"Processes", COL_PURPLE),
    (b"Performance", COL_EMERALD),
    (b"Kernel & HW", COL_AMBER),
];

const POLICIES: [(&[u8], u32); 4] = [
    (b"Balanced", COL_SKY),
    (b"Gaming", COL_ROSE),
    (b"Batch", COL_PURPLE),
    (b"Saver", COL_EMERALD),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Cpu,
    Mem,
    Pid,
    Name,
}

pub struct MonitorApp {
    handle: u64,
    w: i32,
    h: i32,
    pub dirty: bool,
    pub should_exit: bool,
    focused: bool,
    self_pid: u32,

    active_tab: usize,
    hovered_tab: Option<usize>,
    sidebar_pill_y: i32,
    tab_slide_x: i32,

    // Telemetry state
    snap: MonitorSnapshot,
    prev_total_task_ticks: u64,
    prev_core_ticks: [u64; 16],
    last_sample_tick: u64,
    cpu_pct_target: i32, // 0..=1000 (x10)
    cpu_pct_anim: i32,
    ram_pct_target: i32,
    ram_pct_anim: i32,
    heap_pct_target: i32,
    heap_pct_anim: i32,
    core_pct_target: [i32; 16],
    core_pct_anim: [i32; 16],

    // 60-point scrolling sparkline history (0..=100)
    cpu_hist: [u8; HIST_LEN],
    ram_hist: [u8; HIST_LEN],
    hist_head: usize,

    // Process table state
    search_buf: [u8; 24],
    search_len: usize,
    search_focused: bool,
    sort_by: SortBy,
    selected_pid: Option<u32>,
    hovered_row: Option<usize>,
    scroll_y: i32,
    scroll_y_target: i32,

    // Animations & Toast
    pulse_phase: i32,
    blur_dirty: bool,
    toast_msg: [u8; 48],
    toast_len: usize,
    toast_col: u32,
    toast_ttl: i32,
    toast_y_anim: i32,
}

impl MonitorApp {
    pub fn new(handle: u64, w: u32, h: u32) -> Self {
        let mut app = Self {
            handle,
            w: w as i32,
            h: h as i32,
            dirty: true,
            should_exit: false,
            focused: true,
            self_pid: getpid().max(0) as u32,
            active_tab: 0,
            hovered_tab: None,
            sidebar_pill_y: TITLEBAR_H + 16,
            tab_slide_x: 0,
            snap: MonitorSnapshot::EMPTY,
            prev_total_task_ticks: 0,
            prev_core_ticks: [0; 16],
            last_sample_tick: 0,
            cpu_pct_target: 0,
            cpu_pct_anim: 0,
            ram_pct_target: 0,
            ram_pct_anim: 0,
            heap_pct_target: 0,
            heap_pct_anim: 0,
            core_pct_target: [0; 16],
            core_pct_anim: [0; 16],
            cpu_hist: [0; HIST_LEN],
            ram_hist: [0; HIST_LEN],
            hist_head: 0,
            search_buf: [0; 24],
            search_len: 0,
            search_focused: false,
            sort_by: SortBy::Cpu,
            selected_pid: None,
            hovered_row: None,
            scroll_y: 0,
            scroll_y_target: 0,
            pulse_phase: 0,
            blur_dirty: true,
            toast_msg: [0; 48],
            toast_len: 0,
            toast_col: COL_SKY,
            toast_ttl: 0,
            toast_y_anim: 40,
        };
        app.sample_telemetry(0);
        app
    }

    pub fn target_fps(&self) -> u16 {
        if self.snap.refresh_hz >= 30 && self.snap.refresh_hz <= 240 {
            self.snap.refresh_hz
        } else {
            60
        }
    }

    pub fn resize(&mut self, nw: u32, nh: u32) {
        self.w = nw as i32;
        self.h = nh as i32;
        self.blur_dirty = true;
        self.dirty = true;
    }

    pub fn handle_focus(&mut self, focused: bool) {
        self.focused = focused;
        self.dirty = true;
    }

    fn set_toast(&mut self, msg: &[u8], col: u32) {
        let len = msg.len().min(self.toast_msg.len());
        self.toast_msg[..len].copy_from_slice(&msg[..len]);
        self.toast_len = len;
        self.toast_col = col;
        self.toast_ttl = 110;
        self.toast_y_anim = 32;
        self.dirty = true;
    }

    fn sample_telemetry(&mut self, now_ticks: u64) {
        let mut next = MonitorSnapshot::EMPTY;
        if monitor_snapshot(&mut next) <= 0 {
            return;
        }

        let dt = now_ticks.saturating_sub(self.last_sample_tick);
        let online = (next.online_cpus as usize).clamp(1, 16);

        let mut total_busy_delta = 0u64;
        if self.last_sample_tick > 0 && dt > 0 {
            for c in 0..online {
                let delta = next.core_busy_ticks[c].saturating_sub(self.prev_core_ticks[c]);
                total_busy_delta = total_busy_delta.saturating_add(delta);
                let pct = ((delta * 1000) / dt).min(1000) as i32;
                self.core_pct_target[c] = pct;
            }
            let overall = ((total_busy_delta * 1000) / (dt * online as u64)).min(1000) as i32;
            self.cpu_pct_target = overall;
        } else {
            self.cpu_pct_target = 0;
            for c in 0..online {
                self.core_pct_target[c] = 0;
            }
        }

        self.prev_core_ticks = next.core_busy_ticks;
        self.last_sample_tick = now_ticks;

        if next.total_ram_kib > 0 {
            self.ram_pct_target = ((next.used_ram_kib * 1000) / next.total_ram_kib).min(1000) as i32;
        }
        if next.heap_total_bytes > 0 {
            self.heap_pct_target =
                ((next.heap_used_bytes * 1000) / next.heap_total_bytes).min(1000) as i32;
        }

        self.hist_head = (self.hist_head + 1) % HIST_LEN;
        self.cpu_hist[self.hist_head] = (self.cpu_pct_target / 10).clamp(0, 100) as u8;
        self.ram_hist[self.hist_head] = (self.ram_pct_target / 10).clamp(0, 100) as u8;
        self.snap = next;
    }

    pub fn tick_animate(&mut self, now_ticks: u64) {
        self.pulse_phase = (self.pulse_phase + 1) % 120;

        // Sample kernel telemetry every ~300ms (30 ticks at 100 Hz)
        if now_ticks.saturating_sub(self.last_sample_tick) >= 30 {
            self.sample_telemetry(now_ticks);
            self.dirty = true;
        }

        // Smoothly damp sidebar pill & tab transition
        let target_pill_y = TITLEBAR_H + 16 + (self.active_tab as i32) * 42;
        if self.sidebar_pill_y != target_pill_y {
            self.sidebar_pill_y = approach_i32(self.sidebar_pill_y, target_pill_y, 3, 8);
            self.dirty = true;
        }
        if self.tab_slide_x != 0 {
            self.tab_slide_x = approach_i32(self.tab_slide_x, 0, 1, 3);
            self.dirty = true;
        }

        // Smoothly damp gauges
        if self.cpu_pct_anim != self.cpu_pct_target {
            self.cpu_pct_anim = approach_i32(self.cpu_pct_anim, self.cpu_pct_target, 1, 5);
            self.dirty = true;
        }
        if self.ram_pct_anim != self.ram_pct_target {
            self.ram_pct_anim = approach_i32(self.ram_pct_anim, self.ram_pct_target, 1, 5);
            self.dirty = true;
        }
        if self.heap_pct_anim != self.heap_pct_target {
            self.heap_pct_anim = approach_i32(self.heap_pct_anim, self.heap_pct_target, 1, 5);
            self.dirty = true;
        }
        for c in 0..16 {
            if self.core_pct_anim[c] != self.core_pct_target[c] {
                self.core_pct_anim[c] = approach_i32(self.core_pct_anim[c], self.core_pct_target[c], 1, 4);
                self.dirty = true;
            }
        }

        // Smoothly damp process list scroll
        if self.scroll_y != self.scroll_y_target {
            self.scroll_y = approach_i32(self.scroll_y, self.scroll_y_target, 1, 3);
            self.dirty = true;
        }

        // Toast animation
        if self.toast_ttl > 0 {
            self.toast_ttl -= 1;
            self.toast_y_anim = approach_i32(self.toast_y_anim, 0, 1, 3);
            self.dirty = true;
        }
    }

    pub fn handle_key(&mut self, ch: u8) {
        if self.search_focused {
            match ch {
                0x1B => {
                    self.search_focused = false;
                    self.search_len = 0;
                }
                0x08 | 0x7F => {
                    if self.search_len > 0 {
                        self.search_len -= 1;
                    }
                }
                b'\r' | b'\n' => {
                    self.search_focused = false;
                }
                0x20..=0x7E => {
                    if self.search_len < self.search_buf.len() {
                        self.search_buf[self.search_len] = ch;
                        self.search_len += 1;
                    }
                }
                _ => {}
            }
            self.scroll_y_target = 0;
            self.dirty = true;
            return;
        }

        match ch {
            b'1' => { if self.active_tab != 0 { self.active_tab = 0; self.tab_slide_x = 18; } }
            b'2' => { if self.active_tab != 1 { self.active_tab = 1; self.tab_slide_x = 18; } }
            b'3' => { if self.active_tab != 2 { self.active_tab = 2; self.tab_slide_x = 18; } }
            b'4' => { if self.active_tab != 3 { self.active_tab = 3; self.tab_slide_x = 18; } }
            b'/' => {
                if self.active_tab != 1 { self.tab_slide_x = 18; }
                self.active_tab = 1;
                self.search_focused = true;
            }
            b'r' | b'R' => {
                self.sample_telemetry(self.last_sample_tick + 20);
            }
            _ => {}
        }
        self.dirty = true;
    }

    pub fn handle_pointer(&mut self, x: i32, y: i32, detail: u32) {
        let clicked = (detail & BTN_LEFT) != 0;

        // Right-side macOS window buttons in titlebar
        if y < TITLEBAR_H && x >= self.w - 72 {
            if clicked && x >= self.w - 30 {
                self.should_exit = true;
            }
            return;
        }

        // Sidebar tabs
        if x < SIDEBAR_W && y >= TITLEBAR_H + 12 {
            let rel_y = y - (TITLEBAR_H + 16);
            if rel_y >= 0 && rel_y < (TABS.len() as i32) * 42 {
                let idx = (rel_y / 42) as usize;
                self.hovered_tab = Some(idx);
                if clicked {
                    if self.active_tab != idx {
                        self.tab_slide_x = 18;
                    }
                    self.active_tab = idx;
                    self.search_focused = false;
                }
                self.dirty = true;
                return;
            }
            self.hovered_tab = None;

            // Sidebar Scheduler Policy buttons at bottom
            let pol_y0 = self.h - STATUSBAR_H - 122;
            if clicked && y >= pol_y0 && y < pol_y0 + 110 && x >= 14 && x <= SIDEBAR_W - 14 {
                let row = (y - (pol_y0 + 26)) / 22;
                let col = if x < SIDEBAR_W / 2 { 0 } else { 1 };
                if (0..=1).contains(&row) {
                    let pol_idx = (row * 2 + col) as u64;
                    if task_control(4, pol_idx) == 0 {
                        self.snap.sched_policy = pol_idx as u8;
                        self.set_toast(b"Scheduler policy updated", POLICIES[pol_idx as usize].1);
                    }
                }
            }
            self.dirty = true;
            return;
        }
        self.hovered_tab = None;

        // Processes tab interactions
        if self.active_tab == 1 {
            let cx = SIDEBAR_W + 16 + self.tab_slide_x;
            let cw = self.w - SIDEBAR_W - 32;
            let cy = TITLEBAR_H + 14;

            // Search box click
            if clicked && y >= cy && y <= cy + 30 && x >= cx && x <= cx + 220 {
                self.search_focused = true;
                self.dirty = true;
                return;
            } else if clicked {
                self.search_focused = false;
            }

            // Sort pills
            if clicked && y >= cy && y <= cy + 30 && x >= cx + 230 && x <= cx + 430 {
                let rel = (x - (cx + 230)) / 50;
                self.sort_by = match rel {
                    0 => SortBy::Cpu,
                    1 => SortBy::Mem,
                    2 => SortBy::Pid,
                    _ => SortBy::Name,
                };
                self.dirty = true;
                return;
            }

            // Action buttons (Pause/Resume, End Task)
            if clicked && y >= cy && y <= cy + 30 && x >= cx + cw - 176 {
                if let Some(pid) = self.selected_pid {
                    if x >= cx + cw - 86 {
                        if task_control(1, pid as u64) == 0 {
                            self.set_toast(b"Task terminated", COL_ROSE);
                            self.selected_pid = None;
                        } else {
                            self.set_toast(b"Protected kernel/self task", COL_AMBER);
                        }
                    } else {
                        let is_stopped = self.find_task(pid).is_some_and(|t| t.state == 5);
                        let op = if is_stopped { 3 } else { 2 };
                        if task_control(op, pid as u64) == 0 {
                            self.set_toast(
                                if is_stopped { b"Task resumed" } else { b"Task paused" },
                                COL_SKY,
                            );
                        } else {
                            self.set_toast(b"Cannot pause kernel/self task", COL_AMBER);
                        }
                    }
                } else {
                    self.set_toast(b"Select a task first", COL_MUTED);
                }
                self.dirty = true;
                return;
            }

            // Scroll buttons on right of table header
            let hdr_y = cy + 40;
            if clicked && y >= hdr_y && y <= hdr_y + 24 && x >= cx + cw - 56 {
                if x < cx + cw - 28 {
                    self.scroll_y_target = (self.scroll_y_target - 84).max(0);
                } else {
                    self.scroll_y_target += 84;
                }
                self.dirty = true;
                return;
            }

            // Table rows
            let list_y0 = hdr_y + 28;
            let list_y1 = self.h - STATUSBAR_H - 12;
            if y >= list_y0 && y < list_y1 && x >= cx && x <= cx + cw {
                let row_h = 28;
                let idx = ((y - list_y0 + self.scroll_y) / row_h) as usize;
                self.hovered_row = Some(idx);
                if clicked {
                    let mut indices = [0usize; 32];
                    let cnt = self.filtered_sorted_tasks(&mut indices);
                    if idx < cnt {
                        self.selected_pid = Some(self.snap.tasks[indices[idx]].id);
                    }
                }
                self.dirty = true;
                return;
            }
            self.hovered_row = None;
        }
    }

    fn find_task(&self, pid: u32) -> Option<&MonitorTaskEntry> {
        let count = (self.snap.task_count as usize).min(self.snap.tasks.len());
        self.snap.tasks[..count].iter().find(|t| t.id == pid)
    }

    fn filtered_sorted_tasks(&self, out: &mut [usize; 32]) -> usize {
        let total = (self.snap.task_count as usize).min(self.snap.tasks.len());
        let q = &self.search_buf[..self.search_len];
        let mut count = 0usize;
        for i in 0..total {
            let t = &self.snap.tasks[i];
            if !q.is_empty() {
                let name = t.name_bytes();
                let matches = name.windows(q.len()).any(|w| w.eq_ignore_ascii_case(q));
                if !matches {
                    continue;
                }
            }
            out[count] = i;
            count += 1;
        }
        // Simple insertion sort
        for i in 1..count {
            let key_idx = out[i];
            let mut j = i;
            while j > 0 {
                let a = &self.snap.tasks[out[j - 1]];
                let b = &self.snap.tasks[key_idx];
                let swap = match self.sort_by {
                    SortBy::Cpu => b.cpu_ticks > a.cpu_ticks,
                    SortBy::Mem => b.mem_kib > a.mem_kib,
                    SortBy::Pid => b.id < a.id,
                    SortBy::Name => cmp_ascii_nocase(b.name_bytes(), a.name_bytes()),
                };
                if swap {
                    out[j] = out[j - 1];
                    j -= 1;
                } else {
                    break;
                }
            }
            out[j] = key_idx;
        }
        count
    }

    pub fn render(&mut self, buf: &mut [u32], blur: &mut BlurEngine) {
        let w = self.w;
        let h = self.h;

        // Live Aero frosted backdrop
        if self.blur_dirty {
            blur.render_and_blur(0, 0, 14, 210);
            self.blur_dirty = false;
        }
        blit_frosted_backdrop(buf, blur.bg.as_slice(), w, h, true);

        // Window chrome border
        stroke_rounded_rect(buf, w, h, 0, 0, w, h, 10, COL_BORDER);

        // Titlebar
        self.render_titlebar(buf);

        // Sidebar
        self.render_sidebar(buf);

        // Main content area
        match self.active_tab {
            0 => self.render_overview(buf),
            1 => self.render_processes(buf),
            2 => self.render_performance(buf),
            _ => self.render_kernel_hw(buf),
        }

        // Statusbar
        self.render_statusbar(buf);

        // Animated toast
        if self.toast_ttl > 0 && self.toast_len > 0 {
            let tw = (self.toast_len as i32) * 8 + 36;
            let tx = w - tw - 18;
            let ty = h - STATUSBAR_H - 42 + self.toast_y_anim;
            fill_rounded_rect(buf, w, h, tx, ty, tw, 30, 8, argb(0xEE, 0x1A, 0x14, 0x32));
            stroke_rounded_rect(buf, w, h, tx, ty, tw, 30, 8, with_alpha(self.toast_col, 0xB0));
            fill_circle(buf, w, h, tx + 14, ty + 15, 4, self.toast_col);
            font::draw_str(
                buf,
                w,
                h,
                tx + 24,
                ty + 7,
                &self.toast_msg[..self.toast_len],
                COL_TEXT,
            );
        }
    }

    fn render_titlebar(&self, buf: &mut [u32]) {
        let w = self.w;
        let h = self.h;
        fill_rounded_rect_vgrad(
            buf,
            w,
            h,
            1,
            1,
            w - 2,
            TITLEBAR_H - 1,
            9,
            argb(0xC8, 0x20, 0x18, 0x3A),
            argb(0xA8, 0x16, 0x10, 0x28),
            false,
        );
        draw_line_h(buf, w, h, 1, TITLEBAR_H, w - 2, COL_BORDER);

        // App glyph + Title
        fill_rounded_rect(buf, w, h, 14, 11, 24, 24, 6, with_alpha(COL_SKY, 0x35));
        stroke_rounded_rect(buf, w, h, 14, 11, 24, 24, 6, with_alpha(COL_SKY, 0x90));
        // Mini pulse wave inside icon
        draw_line_h(buf, w, h, 18, 23, 4, COL_SKY);
        draw_line_v(buf, w, h, 22, 17, 12, COL_SKY);
        draw_line_v(buf, w, h, 26, 15, 16, COL_PURPLE);
        draw_line_h(buf, w, h, 27, 23, 6, COL_SKY);

        font::draw_str(buf, w, h, 46, 15, b"System Monitor", COL_TEXT);

        // Pulsing LIVE badge
        let pulse = if self.pulse_phase < 60 {
            self.pulse_phase
        } else {
            120 - self.pulse_phase
        };
        let dot_a = (130 + (pulse * 125) / 60) as u8;
        fill_rounded_rect(buf, w, h, 168, 13, 56, 20, 10, argb(0x55, 0x10, 0x38, 0x2C));
        fill_circle(buf, w, h, 179, 23, 4, with_alpha(COL_EMERALD, dot_a));
        font::draw_str(buf, w, h, 188, 17, b"LIVE", COL_EMERALD);

        // Headerbar quick telemetry pills
        let mut num_buf = [0u8; 32];
        let cpu_s = fmt_label_pct(b"CPU ", self.cpu_pct_anim / 10, &mut num_buf);
        fill_rounded_rect(buf, w, h, 236, 13, 82, 20, 10, argb(0x66, 0x22, 0x1B, 0x40));
        font::draw_str(buf, w, h, 246, 17, cpu_s, COL_SKY);

        let ram_s = fmt_label_pct(b"RAM ", self.ram_pct_anim / 10, &mut num_buf);
        fill_rounded_rect(buf, w, h, 324, 13, 82, 20, 10, argb(0x66, 0x22, 0x1B, 0x40));
        font::draw_str(buf, w, h, 334, 17, ram_s, COL_PURPLE);

        let t_s = fmt_label_u64(b"Tasks ", self.snap.task_count as u64, &mut num_buf);
        fill_rounded_rect(buf, w, h, 412, 13, 82, 20, 10, argb(0x66, 0x22, 0x1B, 0x40));
        font::draw_str(buf, w, h, 422, 17, t_s, COL_EMERALD);

        draw_mac_window_buttons_right(buf, w, h, w - 62, w - 40, w - 18, 23, 0, false);
    }

    fn render_sidebar(&self, buf: &mut [u32]) {
        let w = self.w;
        let h = self.h;
        fill_rounded_rect(
            buf,
            w,
            h,
            1,
            TITLEBAR_H + 1,
            SIDEBAR_W - 1,
            h - TITLEBAR_H - STATUSBAR_H - 1,
            0,
            argb(0x98, 0x14, 0x0F, 0x24),
        );
        draw_line_v(
            buf,
            w,
            h,
            SIDEBAR_W,
            TITLEBAR_H + 1,
            h - TITLEBAR_H - STATUSBAR_H - 1,
            COL_BORDER,
        );

        // Animated sliding active pill
        let active_col = TABS[self.active_tab].1;
        fill_rounded_rect(
            buf,
            w,
            h,
            12,
            self.sidebar_pill_y,
            SIDEBAR_W - 24,
            34,
            8,
            with_alpha(active_col, 0x38),
        );
        stroke_rounded_rect(
            buf,
            w,
            h,
            12,
            self.sidebar_pill_y,
            SIDEBAR_W - 24,
            34,
            8,
            with_alpha(active_col, 0x95),
        );
        fill_rounded_rect(buf, w, h, 14, self.sidebar_pill_y + 8, 3, 18, 1, active_col);

        for (i, &(label, col)) in TABS.iter().enumerate() {
            let iy = TITLEBAR_H + 16 + (i as i32) * 42;
            if self.hovered_tab == Some(i) && self.active_tab != i {
                fill_rounded_rect(buf, w, h, 12, iy, SIDEBAR_W - 24, 34, 8, argb(0x30, 0xFF, 0xFF, 0xFF));
            }
            fill_circle(buf, w, h, 28, iy + 17, 4, col);
            let txt_col = if self.active_tab == i { COL_TEXT } else { COL_SUB };
            font::draw_str(buf, w, h, 40, iy + 9, label, txt_col);
        }

        // Scheduler Policy selector at bottom of sidebar
        let pol_y0 = h - STATUSBAR_H - 118;
        fill_rounded_rect(buf, w, h, 10, pol_y0, SIDEBAR_W - 20, 106, 10, COL_CARD);
        stroke_rounded_rect(buf, w, h, 10, pol_y0, SIDEBAR_W - 20, 106, 10, COL_BORDER);
        font::draw_str(buf, w, h, 20, pol_y0 + 8, b"SCHEDULER", COL_MUTED);

        for (i, &(label, col)) in POLICIES.iter().enumerate() {
            let row = (i / 2) as i32;
            let col_idx = (i % 2) as i32;
            let bx = 16 + col_idx * 79;
            let by = pol_y0 + 30 + row * 33;
            let active = self.snap.sched_policy as usize == i;
            let bg = if active { with_alpha(col, 0x45) } else { argb(0x55, 0x1E, 0x18, 0x35) };
            let bd = if active { col } else { argb(0x40, 0x94, 0xA3, 0xB8) };
            fill_rounded_rect(buf, w, h, bx, by, 75, 26, 6, bg);
            stroke_rounded_rect(buf, w, h, bx, by, 75, 26, 6, bd);
            font::draw_str(buf, w, h, bx + 6, by + 6, label, if active { COL_TEXT } else { COL_SUB });
        }
    }

    fn render_overview(&self, buf: &mut [u32]) {
        let w = self.w;
        let h = self.h;
        let cx = SIDEBAR_W + 16 + self.tab_slide_x;
        let cw = w - SIDEBAR_W - 32;
        let cy = TITLEBAR_H + 14;
        let card_w = (cw - 24) / 3;
        let card_h = 166;
        let mut nbuf = [0u8; 40];

        // 1. CPU Gauge Card
        draw_frosted_card(buf, w, h, cx, cy, card_w, card_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, cx + 14, cy + 12, b"CPU UTILIZATION", COL_MUTED);
        draw_radial_gauge(
            buf,
            w,
            h,
            cx + card_w / 2,
            cy + 88,
            46,
            9,
            self.cpu_pct_anim,
            argb(0x40, 0x94, 0xA3, 0xB8),
            COL_SKY,
        );
        let cpu_txt = fmt_pct(self.cpu_pct_anim / 10, &mut nbuf);
        let tw = (cpu_txt.len() as i32) * 8;
        font::draw_str(buf, w, h, cx + card_w / 2 - tw / 2, cy + 80, cpu_txt, COL_TEXT);
        let cores_txt = fmt_label_u64(b"Online Cores: ", self.snap.online_cpus as u64, &mut nbuf);
        font::draw_str(buf, w, h, cx + 14, cy + card_h - 24, cores_txt, COL_SUB);

        // 2. RAM Gauge Card
        let c2x = cx + card_w + 12;
        draw_frosted_card(buf, w, h, c2x, cy, card_w, card_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, c2x + 14, cy + 12, b"PHYSICAL MEMORY", COL_MUTED);
        draw_radial_gauge(
            buf,
            w,
            h,
            c2x + card_w / 2,
            cy + 88,
            46,
            9,
            self.ram_pct_anim,
            argb(0x40, 0x94, 0xA3, 0xB8),
            COL_PURPLE,
        );
        let ram_txt = fmt_pct(self.ram_pct_anim / 10, &mut nbuf);
        let tw = (ram_txt.len() as i32) * 8;
        font::draw_str(buf, w, h, c2x + card_w / 2 - tw / 2, cy + 80, ram_txt, COL_TEXT);
        let used_mib = self.snap.used_ram_kib / 1024;
        let tot_mib = self.snap.total_ram_kib / 1024;
        let mem_s = fmt_two_u64(used_mib, b" / ", tot_mib, b" MiB", &mut nbuf);
        font::draw_str(buf, w, h, c2x + 14, cy + card_h - 24, mem_s, COL_SUB);

        // 3. Kernel Heap & GPU 3D Card
        let c3x = cx + (card_w + 12) * 2;
        draw_frosted_card(buf, w, h, c3x, cy, card_w, card_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, c3x + 14, cy + 12, b"KERNEL HEAP & GPU", COL_MUTED);
        draw_radial_gauge(
            buf,
            w,
            h,
            c3x + card_w / 2,
            cy + 88,
            46,
            9,
            self.heap_pct_anim,
            argb(0x40, 0x94, 0xA3, 0xB8),
            COL_EMERALD,
        );
        let hp_txt = fmt_pct(self.heap_pct_anim / 10, &mut nbuf);
        let tw = (hp_txt.len() as i32) * 8;
        font::draw_str(buf, w, h, c3x + card_w / 2 - tw / 2, cy + 80, hp_txt, COL_TEXT);
        let gpu_txt = if self.snap.gpu_3d_active != 0 {
            b"3D Accel: Active" as &[u8]
        } else {
            b"3D Accel: Standby"
        };
        font::draw_str(
            buf,
            w,
            h,
            c3x + 14,
            cy + card_h - 24,
            gpu_txt,
            if self.snap.gpu_3d_active != 0 { COL_EMERALD } else { COL_SUB },
        );

        // Middle: Live Scrolling CPU & Memory History Chart
        let chart_y = cy + card_h + 14;
        let chart_h = (h - STATUSBAR_H - chart_y - 122).max(110);
        draw_frosted_card(buf, w, h, cx, chart_y, cw, chart_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, cx + 16, chart_y + 12, b"Live Telemetry History", COL_TEXT);
        fill_circle(buf, w, h, cx + cw - 130, chart_y + 20, 4, COL_SKY);
        font::draw_str(buf, w, h, cx + cw - 120, chart_y + 14, b"CPU", COL_SUB);
        fill_circle(buf, w, h, cx + cw - 72, chart_y + 20, 4, COL_PURPLE);
        font::draw_str(buf, w, h, cx + cw - 62, chart_y + 14, b"RAM", COL_SUB);

        draw_area_chart(
            buf,
            w,
            h,
            cx + 16,
            chart_y + 38,
            cw - 32,
            chart_h - 50,
            &self.ram_hist,
            self.hist_head,
            COL_PURPLE,
            with_alpha(COL_PURPLE, 0x55),
            with_alpha(COL_PURPLE, 0x08),
        );
        draw_area_chart(
            buf,
            w,
            h,
            cx + 16,
            chart_y + 38,
            cw - 32,
            chart_h - 50,
            &self.cpu_hist,
            self.hist_head,
            COL_SKY,
            with_alpha(COL_SKY, 0x65),
            with_alpha(COL_SKY, 0x0A),
        );

        // Bottom: Per-Core Load Bars
        let bar_y = chart_y + chart_h + 12;
        let bar_h = h - STATUSBAR_H - bar_y - 10;
        if bar_h >= 70 {
            draw_frosted_card(buf, w, h, cx, bar_y, cw, bar_h, 12, COL_CARD, COL_BORDER);
            font::draw_str(buf, w, h, cx + 16, bar_y + 10, b"PER-CORE TOPOLOGY LOAD", COL_MUTED);
            let online = (self.snap.online_cpus as usize).clamp(1, 8);
            let slot_w = (cw - 32) / (online as i32);
            for c in 0..online {
                let bx = cx + 16 + (c as i32) * slot_w + 4;
                let bw_slot = (slot_w - 8).max(20);
                let pct = self.core_pct_anim[c].clamp(0, 1000);
                let kind_col = match self.snap.core_kinds[c] {
                    2 => COL_SKY,
                    1 => COL_EMERALD,
                    _ => COL_PURPLE,
                };
                let bar_area_h = (bar_h - 46).max(16);
                let fill_h = ((pct * bar_area_h) / 1000).max(3);
                let track_y = bar_y + 28;
                fill_rounded_rect(buf, w, h, bx, track_y, bw_slot, bar_area_h, 5, argb(0x45, 0x1E, 0x18, 0x35));
                fill_rounded_rect(
                    buf,
                    w,
                    h,
                    bx,
                    track_y + bar_area_h - fill_h,
                    bw_slot,
                    fill_h,
                    5,
                    kind_col,
                );
                let clbl = fmt_two_u64(c as u64, b": ", (pct / 10) as u64, b"%", &mut nbuf);
                font::draw_str(buf, w, h, bx + 4, bar_y + bar_h - 16, clbl, COL_SUB);
            }
        }
    }

    fn render_processes(&self, buf: &mut [u32]) {
        let w = self.w;
        let h = self.h;
        let cx = SIDEBAR_W + 16 + self.tab_slide_x;
        let cw = w - SIDEBAR_W - 32;
        let cy = TITLEBAR_H + 14;

        // Top toolbar: Search + Sort + Actions
        let s_bd = if self.search_focused { COL_SKY } else { COL_BORDER };
        fill_rounded_rect(buf, w, h, cx, cy, 220, 30, 8, COL_SURFACE);
        stroke_rounded_rect(buf, w, h, cx, cy, 220, 30, 8, s_bd);
        if self.search_len > 0 {
            font::draw_str(buf, w, h, cx + 10, cy + 9, &self.search_buf[..self.search_len], COL_TEXT);
        } else {
            font::draw_str(buf, w, h, cx + 10, cy + 9, b"Filter tasks (/)...", COL_MUTED);
        }

        // Sort pills
        let sorts: [(SortBy, &[u8]); 4] = [
            (SortBy::Cpu, b"CPU"),
            (SortBy::Mem, b"MEM"),
            (SortBy::Pid, b"PID"),
            (SortBy::Name, b"NAME"),
        ];
        for (i, &(kind, lbl)) in sorts.iter().enumerate() {
            let sx = cx + 230 + (i as i32) * 50;
            let active = self.sort_by == kind;
            fill_rounded_rect(
                buf,
                w,
                h,
                sx,
                cy,
                46,
                30,
                7,
                if active { with_alpha(COL_PURPLE, 0x45) } else { COL_CARD },
            );
            stroke_rounded_rect(
                buf,
                w,
                h,
                sx,
                cy,
                46,
                30,
                7,
                if active { COL_PURPLE } else { COL_BORDER },
            );
            font::draw_str(buf, w, h, sx + 10, cy + 9, lbl, if active { COL_TEXT } else { COL_SUB });
        }

        // Action buttons
        let has_sel = self.selected_pid.is_some();
        let pause_lbl = if self.selected_pid.and_then(|p| self.find_task(p)).is_some_and(|t| t.state == 5) {
            b"Resume" as &[u8]
        } else {
            b"Pause"
        };
        fill_rounded_rect(
            buf,
            w,
            h,
            cx + cw - 176,
            cy,
            84,
            30,
            7,
            if has_sel { with_alpha(COL_SKY, 0x35) } else { COL_CARD },
        );
        stroke_rounded_rect(
            buf,
            w,
            h,
            cx + cw - 176,
            cy,
            84,
            30,
            7,
            if has_sel { COL_SKY } else { COL_BORDER },
        );
        font::draw_str(buf, w, h, cx + cw - 156, cy + 9, pause_lbl, COL_TEXT);

        fill_rounded_rect(
            buf,
            w,
            h,
            cx + cw - 86,
            cy,
            86,
            30,
            7,
            if has_sel { with_alpha(COL_ROSE, 0x40) } else { COL_CARD },
        );
        stroke_rounded_rect(
            buf,
            w,
            h,
            cx + cw - 86,
            cy,
            86,
            30,
            7,
            if has_sel { COL_ROSE } else { COL_BORDER },
        );
        font::draw_str(buf, w, h, cx + cw - 74, cy + 9, b"End Task", COL_TEXT);

        // Table container
        let tbl_y = cy + 40;
        let tbl_h = h - STATUSBAR_H - tbl_y - 10;
        draw_frosted_card(buf, w, h, cx, tbl_y, cw, tbl_h, 12, COL_CARD, COL_BORDER);

        // Header
        fill_rounded_rect(buf, w, h, cx + 1, tbl_y + 1, cw - 2, 26, 10, argb(0x70, 0x24, 0x1C, 0x3E));
        font::draw_str(buf, w, h, cx + 14, tbl_y + 7, b"PID", COL_MUTED);
        font::draw_str(buf, w, h, cx + 68, tbl_y + 7, b"NAME", COL_MUTED);
        font::draw_str(buf, w, h, cx + 270, tbl_y + 7, b"STATE", COL_MUTED);
        font::draw_str(buf, w, h, cx + 345, tbl_y + 7, b"CPU", COL_MUTED);
        font::draw_str(buf, w, h, cx + 400, tbl_y + 7, b"TICKS", COL_MUTED);
        font::draw_str(buf, w, h, cx + 485, tbl_y + 7, b"MEMORY", COL_MUTED);

        // Up/Down scroll controls
        fill_rounded_rect(buf, w, h, cx + cw - 54, tbl_y + 4, 22, 18, 4, COL_SURFACE);
        font::draw_str(buf, w, h, cx + cw - 47, tbl_y + 7, b"^", COL_SUB);
        fill_rounded_rect(buf, w, h, cx + cw - 28, tbl_y + 4, 22, 18, 4, COL_SURFACE);
        font::draw_str(buf, w, h, cx + cw - 21, tbl_y + 7, b"v", COL_SUB);

        let mut indices = [0usize; 32];
        let count = self.filtered_sorted_tasks(&mut indices);
        let row_h = 28;
        let list_y0 = tbl_y + 28;
        let list_y1 = tbl_y + tbl_h - 6;
        let mut nbuf = [0u8; 32];

        for row in 0..count {
            let ry = list_y0 + (row as i32) * row_h - self.scroll_y;
            if ry + row_h <= list_y0 || ry >= list_y1 {
                continue;
            }
            let t = &self.snap.tasks[indices[row]];
            let is_sel = self.selected_pid == Some(t.id);
            let is_hov = self.hovered_row == Some(row);

            if is_sel {
                fill_rounded_rect(buf, w, h, cx + 6, ry + 1, cw - 12, row_h - 2, 6, with_alpha(COL_PURPLE, 0x45));
                stroke_rounded_rect(buf, w, h, cx + 6, ry + 1, cw - 12, row_h - 2, 6, with_alpha(COL_PURPLE, 0x90));
            } else if is_hov {
                fill_rounded_rect(buf, w, h, cx + 6, ry + 1, cw - 12, row_h - 2, 6, argb(0x28, 0xFF, 0xFF, 0xFF));
            }

            let pid_s = fmt_u64(t.id as u64, &mut nbuf);
            font::draw_str(buf, w, h, cx + 14, ry + 8, pid_s, COL_SUB);

            let name_col = if t.id == self.self_pid {
                COL_SKY
            } else if t.is_native != 0 {
                COL_TEXT
            } else {
                COL_SUB
            };
            font::draw_str(buf, w, h, cx + 68, ry + 8, t.name_bytes(), name_col);

            let (st_lbl, st_col) = match t.state {
                1 => (b"RUN" as &[u8], COL_EMERALD),
                2 => (b"RDY" as &[u8], COL_SKY),
                3 => (b"SLP" as &[u8], COL_MUTED),
                4 => (b"BLK" as &[u8], COL_AMBER),
                5 => (b"STP" as &[u8], COL_ROSE),
                _ => (b"UNK" as &[u8], COL_MUTED),
            };
            fill_rounded_rect(buf, w, h, cx + 266, ry + 5, 44, 18, 5, with_alpha(st_col, 0x30));
            font::draw_str(buf, w, h, cx + 275, ry + 8, st_lbl, st_col);

            let cpu_s = fmt_label_u64(b"C", t.cpu_id as u64, &mut nbuf);
            font::draw_str(buf, w, h, cx + 345, ry + 8, cpu_s, COL_SUB);

            let ticks_s = fmt_u64(t.cpu_ticks, &mut nbuf);
            font::draw_str(buf, w, h, cx + 400, ry + 8, ticks_s, COL_SUB);

            let mem_s = fmt_two_u64(t.mem_kib as u64, b"", 0, b" KiB", &mut nbuf);
            font::draw_str(buf, w, h, cx + 485, ry + 8, mem_s, COL_TEXT);
        }
    }

    fn render_performance(&self, buf: &mut [u32]) {
        let w = self.w;
        let h = self.h;
        let cx = SIDEBAR_W + 16 + self.tab_slide_x;
        let cw = w - SIDEBAR_W - 32;
        let cy = TITLEBAR_H + 14;
        let half_h = (h - STATUSBAR_H - cy - 22) / 2;
        let mut nbuf = [0u8; 32];

        // CPU Graph Card
        draw_frosted_card(buf, w, h, cx, cy, cw, half_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, cx + 16, cy + 12, b"CPU Load & Core Utilization", COL_TEXT);
        let cp = fmt_pct(self.cpu_pct_anim / 10, &mut nbuf);
        font::draw_str(buf, w, h, cx + cw - 68, cy + 12, cp, COL_SKY);
        draw_area_chart(
            buf,
            w,
            h,
            cx + 16,
            cy + 40,
            cw - 32,
            half_h - 82,
            &self.cpu_hist,
            self.hist_head,
            COL_SKY,
            with_alpha(COL_SKY, 0x65),
            with_alpha(COL_SKY, 0x08),
        );

        let online = (self.snap.online_cpus as usize).clamp(1, 8);
        let chip_w = (cw - 32) / (online as i32);
        for c in 0..online {
            let bx = cx + 16 + (c as i32) * chip_w;
            let by = cy + half_h - 32;
            let kind = match self.snap.core_kinds[c] {
                2 => b"P" as &[u8],
                1 => b"E",
                _ => b"C",
            };
            let lbl = fmt_two_u64(c as u64, b": ", (self.core_pct_anim[c] / 10) as u64, b"%", &mut nbuf);
            font::draw_str(buf, w, h, bx, by, kind, COL_SKY);
            font::draw_str(buf, w, h, bx + 12, by, lbl, COL_SUB);
        }

        // Memory Graph Card
        let m_y = cy + half_h + 12;
        draw_frosted_card(buf, w, h, cx, m_y, cw, half_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, cx + 16, m_y + 12, b"Memory & ZRAM Pressure", COL_TEXT);
        let rp = fmt_pct(self.ram_pct_anim / 10, &mut nbuf);
        font::draw_str(buf, w, h, cx + cw - 68, m_y + 12, rp, COL_PURPLE);
        draw_area_chart(
            buf,
            w,
            h,
            cx + 16,
            m_y + 40,
            cw - 32,
            half_h - 56,
            &self.ram_hist,
            self.hist_head,
            COL_PURPLE,
            with_alpha(COL_PURPLE, 0x65),
            with_alpha(COL_PURPLE, 0x08),
        );
    }

    fn render_kernel_hw(&self, buf: &mut [u32]) {
        let w = self.w;
        let h = self.h;
        let cx = SIDEBAR_W + 16 + self.tab_slide_x;
        let cw = w - SIDEBAR_W - 32;
        let cy = TITLEBAR_H + 14;
        let card_w = (cw - 12) / 2;
        let card_h = (h - STATUSBAR_H - cy - 22) / 2;
        let mut nbuf = [0u8; 48];

        // 1. CPU & Topology
        draw_frosted_card(buf, w, h, cx, cy, card_w, card_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, cx + 16, cy + 14, b"Processor & Topology", COL_SKY);
        font::draw_str(buf, w, h, cx + 16, cy + 44, self.snap.brand_bytes(), COL_TEXT);
        let oc = fmt_label_u64(b"Online CPUs: ", self.snap.online_cpus as u64, &mut nbuf);
        font::draw_str(buf, w, h, cx + 16, cy + 72, oc, COL_SUB);
        let pol = POLICIES[(self.snap.sched_policy as usize).min(3)].0;
        font::draw_str(buf, w, h, cx + 16, cy + 96, b"sched-ext Policy:", COL_MUTED);
        font::draw_str(buf, w, h, cx + 146, cy + 96, pol, COL_EMERALD);

        // 2. Memory & ZRAM
        let c2x = cx + card_w + 12;
        draw_frosted_card(buf, w, h, c2x, cy, card_w, card_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, c2x + 16, cy + 14, b"Memory & Compression", COL_PURPLE);
        let m1 = fmt_two_u64(self.snap.used_ram_kib / 1024, b" / ", self.snap.total_ram_kib / 1024, b" MiB", &mut nbuf);
        font::draw_str(buf, w, h, c2x + 16, cy + 44, m1, COL_TEXT);
        let h1 = fmt_two_u64(self.snap.heap_used_bytes / 1024, b" / ", self.snap.heap_total_bytes / 1024, b" KiB Heap", &mut nbuf);
        font::draw_str(buf, w, h, c2x + 16, cy + 72, h1, COL_SUB);
        let z1 = fmt_label_u64(b"ZRAM Compressed Pages: ", self.snap.zram_pages as u64, &mut nbuf);
        font::draw_str(buf, w, h, c2x + 16, cy + 96, z1, COL_SUB);

        // 3. Graphics & Storage
        let r2y = cy + card_h + 12;
        draw_frosted_card(buf, w, h, cx, r2y, card_w, card_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, cx + 16, r2y + 14, b"Graphics & Storage", COL_EMERALD);
        font::draw_str(
            buf,
            w,
            h,
            cx + 16,
            r2y + 44,
            if self.snap.gpu_3d_active != 0 {
                b"GPU 3D Engine: Active (Hardware Ring)" as &[u8]
            } else {
                b"GPU 3D Engine: Software Fallback" as &[u8]
            },
            COL_TEXT,
        );
        font::draw_str(
            buf,
            w,
            h,
            cx + 16,
            r2y + 72,
            if self.snap.disk_mounted != 0 {
                b"Root Filesystem: PurpleFS v2 Mounted" as &[u8]
            } else {
                b"Root Filesystem: RAM VFS" as &[u8]
            },
            COL_SUB,
        );

        // 4. Kernel Isolation
        draw_frosted_card(buf, w, h, c2x, r2y, card_w, card_h, 12, COL_CARD, COL_BORDER);
        font::draw_str(buf, w, h, c2x + 16, r2y + 14, b"Kernel & Isolation", COL_AMBER);
        let tc = fmt_label_u64(b"Active Tasks: ", self.snap.task_count as u64, &mut nbuf);
        font::draw_str(buf, w, h, c2x + 16, r2y + 44, tc, COL_TEXT);
        font::draw_str(buf, w, h, c2x + 16, r2y + 72, b"Subsystems: RCU, eBPF, io_uring, KVM", COL_SUB);
        font::draw_str(buf, w, h, c2x + 16, r2y + 96, b"Protection: W^X, cgroups, LivePatch", COL_SUB);
    }

    fn render_statusbar(&self, buf: &mut [u32]) {
        let w = self.w;
        let h = self.h;
        let y = h - STATUSBAR_H;
        fill_rounded_rect(buf, w, h, 1, y, w - 2, STATUSBAR_H - 1, 8, argb(0xC0, 0x12, 0x0E, 0x22));
        draw_line_h(buf, w, h, 1, y, w - 2, COL_BORDER);

        font::draw_str(
            buf,
            w,
            h,
            14,
            y + 7,
            b"Purple Monitor v1.0  |  Keys: 1-4 Tabs, / Filter, R Refresh",
            COL_MUTED,
        );

        let secs = self.snap.ticks / 100;
        let mut nbuf = [0u8; 32];
        let up = fmt_uptime(secs, &mut nbuf);
        font::draw_str(buf, w, h, w - 154, y + 7, up, COL_SUB);
    }
}

fn cmp_ascii_nocase(a: &[u8], b: &[u8]) -> bool {
    let n = a.len().min(b.len());
    for i in 0..n {
        let ca = a[i].to_ascii_lowercase();
        let cb = b[i].to_ascii_lowercase();
        if ca != cb {
            return ca < cb;
        }
    }
    a.len() < b.len()
}

fn push_u64(buf: &mut [u8], pos: &mut usize, mut v: u64) {
    if v == 0 {
        if *pos < buf.len() {
            buf[*pos] = b'0';
            *pos += 1;
        }
        return;
    }
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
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

fn push_bytes(buf: &mut [u8], pos: &mut usize, s: &[u8]) {
    for &b in s {
        if *pos < buf.len() {
            buf[*pos] = b;
            *pos += 1;
        }
    }
}

fn fmt_u64<'a>(v: u64, out: &'a mut [u8]) -> &'a [u8] {
    let mut p = 0;
    push_u64(out, &mut p, v);
    &out[..p]
}

fn fmt_pct<'a>(v: i32, out: &'a mut [u8]) -> &'a [u8] {
    let mut p = 0;
    push_u64(out, &mut p, v.max(0) as u64);
    push_bytes(out, &mut p, b"%");
    &out[..p]
}

fn fmt_label_pct<'a>(lbl: &[u8], v: i32, out: &'a mut [u8]) -> &'a [u8] {
    let mut p = 0;
    push_bytes(out, &mut p, lbl);
    push_u64(out, &mut p, v.max(0) as u64);
    push_bytes(out, &mut p, b"%");
    &out[..p]
}

fn fmt_label_u64<'a>(lbl: &[u8], v: u64, out: &'a mut [u8]) -> &'a [u8] {
    let mut p = 0;
    push_bytes(out, &mut p, lbl);
    push_u64(out, &mut p, v);
    &out[..p]
}

fn fmt_two_u64<'a>(a: u64, mid: &[u8], b: u64, suf: &[u8], out: &'a mut [u8]) -> &'a [u8] {
    let mut p = 0;
    push_u64(out, &mut p, a);
    if !mid.is_empty() {
        push_bytes(out, &mut p, mid);
        push_u64(out, &mut p, b);
    }
    push_bytes(out, &mut p, suf);
    &out[..p]
}

fn fmt_uptime<'a>(secs: u64, out: &'a mut [u8]) -> &'a [u8] {
    let mut p = 0;
    push_bytes(out, &mut p, b"Uptime ");
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h < 10 { push_bytes(out, &mut p, b"0"); }
    push_u64(out, &mut p, h);
    push_bytes(out, &mut p, b":");
    if m < 10 { push_bytes(out, &mut p, b"0"); }
    push_u64(out, &mut p, m);
    push_bytes(out, &mut p, b":");
    if s < 10 { push_bytes(out, &mut p, b"0"); }
    push_u64(out, &mut p, s);
    &out[..p]
}
