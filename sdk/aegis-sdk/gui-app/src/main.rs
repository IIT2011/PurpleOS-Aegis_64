//! Purple Studio — GUI for the Aegis64/PurpleOS SDK.
//!
//! One window for the whole developer loop:
//! - browse + edit native app sources (project tree + editor + save)
//! - run real `aegis` actions (doctor/build/check/compile/package/inspect)
//!   with streamed output
//! - boot the Dev OS in QEMU and drive it live from the GUI: serial
//!   output streams into the Serial pane, and the input box types into
//!   the dev OS (e.g. `zyrix list`, `launch <id>`, then `y` at prompts)
//! - every SDK command from `sdkcmds.dtbase` listed by category
//!
//! The GUI never fabricates results: buttons spawn the real `aegis`
//! binary and QEMU; output shown is their actual output.

mod assistant;
mod config;
mod dialog;
mod dtbase;
mod screenshot;
mod runner;

use runner::{find_aegis, UiEvent};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

/// Editor highlight font size (UI zoom scales it from here).
const EDITOR_FONT_SIZE: f32 = 13.5;
/// Brand logo (crystal-P, pink→cyan), embedded at compile time.
/// Processed from the original: downscaled to 1024px wide with
/// luminance-keyed transparency so it blends on any background.
const LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");
/// Cinematic splash duration before the main UI is revealed.
const SPLASH_DURATION: f32 = 2.4;
/// Max project-tree depth shown (watcher uses its own snapshot limit).
const MAX_TREE_DEPTH: usize = 6;
/// Hard caps so selecting `/` or `~` can't freeze the UI scanning the
/// whole disk (tree render / watcher snapshots).
const MAX_TREE_ENTRIES: usize = 5000;
/// Editor refuses files larger than this (would freeze highlighting).
const MAX_OPEN_FILE_BYTES: u64 = 2_000_000;

fn looks_like_sdk_root(d: &Path) -> bool {
    d.join("sdkcmds.dtbase").exists()
        || d.join("SDK/sdkcmds.dtbase").exists()
        || d.join("libraries/apapplication/Cargo.toml").exists()
}

fn find_sdk_root() -> PathBuf {
    if let Ok(p) = std::env::var("AEGIS_SDK_ROOT") {
        let path = PathBuf::from(&p);
        // Trust the env only when it actually points at an SDK (this
        // checkout, an AppImage mount, ...); a stale value falls through
        // to discovery instead of silently breaking dtbase/aegis lookup.
        if looks_like_sdk_root(&path) {
            return path;
        }
    }
    // Walk ancestors of the executable (AppImage usr/bin, cargo target
    // dirs, dist layout), then of the cwd (cargo run from a subdir).
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.to_path_buf()));
    let cwd = std::env::current_dir().ok();
    for start in [exe_dir, cwd.clone()].into_iter().flatten() {
        let mut dir: Option<PathBuf> = Some(start);
        while let Some(d) = dir {
            if d.join("SDK/sdkcmds.dtbase").exists() {
                return d.join("SDK");
            }
            if looks_like_sdk_root(&d) {
                return d;
            }
            dir = d.parent().map(|p| p.to_path_buf());
        }
    }
    cwd.unwrap_or_else(|| PathBuf::from("."))
}

/// Locate the applications checkout (`Aegis_Purple-Applications/
/// applications`) relative to the SDK root or `$PURPLE_APPS_DIR`.
/// Searches every ancestor — the old code joined one fixed parent and
/// missed after the SDK was relocated into `sdk/aegis-sdk/`.
fn find_apps_dir(sdk_root: &Path) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("PURPLE_APPS_DIR") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    for anc in sdk_root.ancestors() {
        for cand in [
            anc.join("Aegis_Purple-Applications/applications"),
            anc.join("../Aegis_Purple-Applications/applications"),
        ] {
            if cand.is_dir() {
                return cand.canonicalize().ok().or(Some(cand));
            }
        }
    }
    None
}

fn first_bundle_in(dir: &Path) -> Option<PathBuf> {
    let read = std::fs::read_dir(dir).ok()?;
    let mut found: Vec<PathBuf> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "apapplication"))
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Find a real `.apapplication` to seed the inspector (screenshot mode):
/// search ancestors for `build/applications/*.apapplication`. The old
/// code built one brittle relative path that never existed post-move.
fn find_seed_bundle(sdk_root: &Path) -> PathBuf {
    if let Ok(p) = std::env::var("PURPLE_SEED_BUNDLE") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    for anc in sdk_root.ancestors() {
        if let Some(f) = first_bundle_in(&anc.join("build/applications")) {
            return f;
        }
        if let Some(f) = first_bundle_in(&anc.join("PurpleOS-Aegis_64/build/applications")) {
            return f;
        }
    }
    PathBuf::new()
}

#[derive(Clone)]
struct Tab {
    path: PathBuf,
    text: String,
    dirty: bool,
    external_changed: bool,
    deleted: bool,
}

struct StudioApp {
    tabs: Vec<Tab>,
    active_tab: usize,
    sdk_root: PathBuf,
    db: Option<dtbase::Database>,
    aegis: PathBuf,
    project_dir: PathBuf,
    apps_dir: Option<PathBuf>,
    tree: Vec<(PathBuf, usize, bool)>,
    collapsed_dirs: HashSet<PathBuf>,
    output: VecDeque<String>,
    serial_output: VecDeque<String>,
    serial_input: String,
    display: String,
    memory: String,
    qemu_backends: Vec<String>,
    settings: config::Settings,
    show_settings: bool,
    fullscreen: bool,
    zoom_applied: bool,
    dialog_rx: Option<dialog::PickReceiver>,
    dialog_since: Option<std::time::Instant>,
    dialog_for_file: bool,
    dialog_initial: PathBuf,
    browser: Option<dialog::BrowserState>,
    status: String,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    action_child: Option<Child>,
    qemu: Option<runner::QemuSession>,
    show_display: bool,
    qemu_fb: Option<Arc<Mutex<runner::Framebuffer>>>,
    fb_texture: Option<egui::TextureHandle>,
    fb_seen_version: u64,
    display_last: Option<(i32, i32)>,
    display_fit: bool,
    display_focused: bool,
    logo_texture: Option<egui::TextureHandle>,
    splash_done: bool,
    splash_started: std::time::Instant,
    show_consoles: bool,
    startup_resize_attempts: u32,
    prev_mods: egui::Modifiers,
    compile_embed: bool,
    selected_cmd: Option<String>,
    cmd_filter: String,
    themed: bool,
    // Terminal (blank, sdkcmds.dtbase-attached) state
    term_lines: VecDeque<String>,
    term_input: String,
    term_history: Vec<String>,
    term_hist_idx: Option<usize>,
    term_attached: bool,
    find_text: String,
    replace_text: String,
    find_status: String,
    insp_path: String,
    insp_lines: Vec<String>,
    insp_collect: bool,
    watch_patterns: Vec<String>,
    watch_input: String,
    pending_new: Option<PathBuf>,
    confirm_close: Option<usize>,
    watcher_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ai_messages: Vec<(String, String)>,
    ai_input: String,
    ai_mode: assistant::AiMode,
    ai_cmd: String,
    ai_model: String,
    ai_auto: bool,
    ai_endpoint: String,
    ai_tool: String,
    ai_pending: Vec<String>,
    ai_collect: bool,
    ai_busy: bool,
    ai_next_id: i64,
    ai_detected_cache: Option<(String, bool)>,
    http_temp_file: Option<PathBuf>,
    action_exit: Option<(std::process::ExitStatus, u8)>,
    pair_collect: bool,
    pair_kind: String,
    pair_lines: Vec<String>,
    pair_version: String,
    pair_auth: Option<bool>,
    pair_tested: Option<bool>,
    mcp_tx: Option<Sender<String>>,
    mcp_child: Option<Child>,
    newapp_name: String,
    newapp_template: String,
    term_tx: Sender<UiEvent>,
    term_rx: Receiver<UiEvent>,
    term_child: Option<Child>,
    term_focused: bool,
}

impl StudioApp {
    fn new() -> Self {
        let sdk_root = find_sdk_root();
        let db = {
            // New layout: dtbase at the SDK root; old: under SDK/.
            let direct = sdk_root.join("sdkcmds.dtbase");
            let legacy = sdk_root.join("SDK/sdkcmds.dtbase");
            let p = if direct.exists() { direct } else { legacy };
            dtbase::load(&p).ok()
        };
        let (tx, rx) = runner::make_channel();
        let (term_tx, term_rx) = runner::make_channel();
        let aegis = find_aegis(&sdk_root);
        let settings = config::Settings::load();
        // Apply persisted AI defaults over the fields below (env wins
        // for the command, as before).
        let env_ai_cmd = std::env::var("STUDIO_OPENCODE_BIN").ok();
        let ai_cmd_initial = env_ai_cmd
            .clone()
            .unwrap_or_else(|| if settings.ai_cmd.is_empty() { "opencode".to_string() } else { settings.ai_cmd.clone() });
        let ai_model_initial = std::env::var("STUDIO_AI_MODEL").unwrap_or(settings.ai_model.clone());
        let ai_endpoint_initial = std::env::var("OPENAI_BASE_URL")
            .unwrap_or_else(|_| if settings.ai_endpoint.is_empty() {
                "https://api.openai.com/v1".to_string()
            } else {
                settings.ai_endpoint.clone()
            });
        let show_consoles_initial = settings.show_consoles;
        let ai_mode_initial = match settings.ai_mode.as_str() {
            "mcp" => assistant::AiMode::Mcp,
            "http" => assistant::AiMode::Http,
            _ => assistant::AiMode::OpenCode,
        };
        // QEMU defaults: detected, not hardcoded (persisted values win).
        let qemu_backends = runner::qemu_display_backends();
        let has_display_session = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var_os("DISPLAY").is_some();
        let display_initial = if settings.display.is_empty() {
            runner::choose_display_backend(&qemu_backends, has_display_session)
        } else {
            settings.display.clone()
        };
        let memory_initial = if settings.memory.is_empty() {
            config::detect_memory_label()
        } else {
            settings.memory.clone()
        };
        let apps_dir = find_apps_dir(&sdk_root);
        let mut app = Self {
            sdk_root,
            db,
            aegis,
            project_dir: PathBuf::new(),
            apps_dir,
            tree: Vec::new(),
            collapsed_dirs: HashSet::new(),
            tabs: Vec::new(),
            active_tab: 0,
            output: VecDeque::new(),
            serial_output: VecDeque::new(),
            serial_input: String::new(),
            display: display_initial,
            memory: memory_initial,
            qemu_backends,
            settings,
            show_settings: false,
            fullscreen: false,
            zoom_applied: false,
            dialog_rx: None,
            dialog_since: None,
            dialog_for_file: false,
            dialog_initial: PathBuf::new(),
            browser: None,
            status: "ready".to_string(),
            tx,
            rx,
            action_child: None,
            qemu: None,
            show_display: false,
            qemu_fb: None,
            fb_texture: None,
            fb_seen_version: 0,
            display_last: None,
            display_fit: false,
            display_focused: false,
            logo_texture: None,
            // Skip the splash in headless capture (unless forced, for
            // verification) or when explicitly opted out.
            splash_done: std::env::var_os("PURPLE_STUDIO_NO_SPLASH").is_some()
                || (std::env::var_os("PURPLE_STUDIO_SCREENSHOT").is_some()
                    && std::env::var_os("PURPLE_STUDIO_FORCE_SPLASH").is_none()),
            splash_started: std::time::Instant::now(),
            show_consoles: show_consoles_initial,
            startup_resize_attempts: 180,
            prev_mods: egui::Modifiers::default(),
            compile_embed: false,
            selected_cmd: None,
            cmd_filter: String::new(),
            themed: false,
            term_lines: VecDeque::new(),
            term_input: String::new(),
            term_history: Vec::new(),
            term_hist_idx: None,
            term_attached: true,
            find_text: String::new(),
            replace_text: String::new(),
            find_status: String::new(),
            insp_path: String::new(),
            insp_lines: Vec::new(),
            insp_collect: false,
            watch_patterns: Vec::new(),
            watch_input: String::new(),
            pending_new: None,
            confirm_close: None,
            watcher_stop: None,
            ai_messages: Vec::new(),
            ai_input: String::new(),
            ai_mode: ai_mode_initial,
            ai_cmd: ai_cmd_initial,
            ai_model: ai_model_initial,
            ai_auto: false,
            ai_endpoint: ai_endpoint_initial,
            ai_tool: "chat".to_string(),
            ai_pending: Vec::new(),
            ai_collect: false,
            ai_busy: false,
            ai_next_id: 10,
            ai_detected_cache: None,
            http_temp_file: None,
            action_exit: None,
            pair_collect: false,
            pair_kind: String::new(),
            pair_lines: Vec::new(),
            pair_version: String::new(),
            pair_auth: None,
            pair_tested: None,
            mcp_tx: None,
            mcp_child: None,
            newapp_name: String::new(),
            newapp_template: "ui".to_string(),
            term_tx,
            term_rx,
            term_child: None,
            term_focused: false,
        };
        // Default project: persisted choice if it still exists, else the
        // integrated Purple Files app (found dynamically), else the SDK.
        let persisted = app.settings.project_dir.clone();
        let purple_files = app.apps_dir.as_ref().map(|d| d.join("purple-files"));
        app.project_dir = if persisted.is_dir() {
            persisted
        } else if let Some(pf) = purple_files.filter(|p| p.is_dir()) {
            pf
        } else if let Some(apps) = &app.apps_dir {
            apps.clone()
        } else {
            app.sdk_root.clone()
        };
        app.refresh_tree();
        app.start_watcher();
        // Don't spawn `opencode --version` from every unit test that
        // constructs the app (slow + noisy); live state still updates
        // from the panel's Check buttons.
        if !cfg!(test) && app.ai_mode == assistant::AiMode::OpenCode {
            app.pair_check_version();
        }
        app.log(format!("Purple Studio ready — SDK: {}", app.sdk_root.display()));
        app.log(format!("aegis binary: {}", app.aegis.display()));
        if let Some(db) = &app.db {
            app.log(format!("sdkcmds.dtbase: {} commands, checksum {}", db.records.len(), if db.checksum_ok { "OK" } else { "MISMATCH" }));
        } else {
            app.log("sdkcmds.dtbase not loaded (run: aegis cmd generate)".into());
        }
        app
    }

    fn log(&mut self, line: String) {
        self.output.push_back(line);
        while self.output.len() > self.settings.max_lines {
            self.output.pop_front();
        }
    }

    /// Fold live fields back into Settings and write the config file.
    fn persist_settings(&mut self) {
        self.settings.display = self.display.clone();
        self.settings.memory = self.memory.clone();
        self.settings.project_dir = self.project_dir.clone();
        self.settings.ai_mode = match self.ai_mode {
            assistant::AiMode::OpenCode => "opencode".to_string(),
            assistant::AiMode::Mcp => "mcp".to_string(),
            assistant::AiMode::Http => "http".to_string(),
        };
        self.settings.ai_cmd = self.ai_cmd.clone();
        self.settings.ai_model = self.ai_model.clone();
        self.settings.ai_endpoint = self.ai_endpoint.clone();
        self.settings.show_consoles = self.show_consoles;
        self.settings.save();
    }

    fn active_idx(&self) -> Option<usize> {
        if self.tabs.is_empty() {
            None
        } else {
            Some(self.active_tab.min(self.tabs.len() - 1))
        }
    }

    /// Switch project: stop the old watcher, refresh the tree, start a
    /// new watcher, persist the choice. The one path every project
    /// change (typed, dialog, browser, new-app) goes through.
    fn set_project_dir(&mut self, path: PathBuf) {
        self.project_dir = path;
        self.collapsed_dirs.clear();
        self.refresh_tree();
        self.start_watcher();
        self.persist_settings();
    }

    fn home_or_project(&self) -> PathBuf {
        if self.project_dir.is_dir() {
            self.project_dir.clone()
        } else {
            dialog::home_dir()
        }
    }

    /// Ask the OS (portal/KDE dialog/kdialog/zenity) for a folder, on a
    /// worker thread. Falls back to the internal browser if no native
    /// dialog exists on this machine.
    /// True when no dialog is pending, or the pending one is stale
    /// (open >2s with no outcome — e.g. the user already cancelled it
    /// but the picker never reported back) and has been cleared so a
    /// fresh picker can spawn. Never dead-ends the user.
    fn dialog_ready_to_open(&mut self) -> bool {
        if self.dialog_rx.is_none() {
            return true;
        }
        let stale = self
            .dialog_since
            .map(|t| t.elapsed() >= std::time::Duration::from_secs(2))
            .unwrap_or(true);
        if stale {
            // Dropping the receiver orphans the picker thread; its
            // eventual send fails silently. The native dialog the user
            // already closed can't come back from that.
            self.dialog_rx = None;
            self.dialog_since = None;
            self.log("previous dialog never reported back (closed?) — cleared, reopening".into());
            true
        } else {
            self.log("dialog still open — cancel/close it first (click Browse again in a moment to force-reset)".into());
            false
        }
    }

    fn open_folder_dialog(&mut self) {
        if !self.dialog_ready_to_open() {
            return;
        }
        let initial = self.home_or_project();
        self.dialog_initial = initial.clone();
        self.dialog_for_file = false;
        self.dialog_rx = Some(dialog::spawn_picker(initial, "Open Project Folder", true));
        self.dialog_since = Some(std::time::Instant::now());
        self.log("opening native folder dialog…".into());
    }

    fn open_file_dialog(&mut self) {
        if !self.dialog_ready_to_open() {
            return;
        }
        let initial = if self.insp_path.is_empty() {
            self.home_or_project()
        } else {
            PathBuf::from(&self.insp_path)
        };
        self.dialog_initial = self.home_or_project();
        self.dialog_for_file = true;
        self.dialog_rx = Some(dialog::spawn_picker(initial, "Open Bundle / Module", false));
        self.dialog_since = Some(std::time::Instant::now());
        self.log("opening native file dialog…".into());
    }

    fn open_internal_browser(&mut self, mode: dialog::BrowserMode) {
        let start = if self.dialog_initial.is_dir() && !self.dialog_initial.as_os_str().is_empty() {
            self.dialog_initial.clone()
        } else {
            self.home_or_project()
        };
        self.browser = Some(dialog::BrowserState::new(start, mode));
    }

    fn poll_dialog(&mut self) {
        let Some(rx) = &self.dialog_rx else { return };
        let result = rx.try_recv();
        // Picker thread gone without sending (panic/killed): clear the
        // pending state instead of wedging on "already open" forever.
        if matches!(result, Err(std::sync::mpsc::TryRecvError::Disconnected)) {
            self.dialog_rx = None;
            self.dialog_since = None;
            self.log("dialog closed without a result — cleared, you can reopen it".into());
            return;
        }
        let Ok(outcome) = result else { return };
        self.dialog_rx = None;
        self.dialog_since = None;
        match outcome {
            dialog::PickOutcome::Selected(path) => {
                if self.dialog_for_file {
                    self.insp_path = path.display().to_string();
                    self.log(format!("selected file {}", path.display()));
                } else if path.is_dir() {
                    self.log(format!("folder selected: {}", path.display()));
                    self.set_project_dir(path);
                } else {
                    self.log(format!("selected (not a folder): {}", path.display()));
                    self.open_file(&path);
                }
            }
            dialog::PickOutcome::Cancelled => self.log("dialog cancelled".into()),
            dialog::PickOutcome::Unavailable(why) => {
                self.log(format!("no native dialog ({why}); using built-in browser"));
                let mode = if self.dialog_for_file {
                    dialog::BrowserMode::File
                } else {
                    dialog::BrowserMode::Folder
                };
                self.open_internal_browser(mode);
            }
        }
    }

    fn push_ai(&mut self, role: &str, text: String) {
        self.ai_messages.push((role.to_string(), text));
        // Cap history (256 messages ~= 128 exchanges) so a long session
        // cannot grow memory without bound.
        let excess = self.ai_messages.len().saturating_sub(256);
        if excess > 0 {
            self.ai_messages.drain(0..excess);
        }
    }

    fn refresh_tree(&mut self) {
        self.tree.clear();
        fn walk(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, usize, bool)>, truncated: &mut bool) {
            if depth > MAX_TREE_DEPTH || *truncated {
                return;
            }
            let Ok(read) = std::fs::read_dir(dir) else { return };
            let mut entries: Vec<_> = read.flatten().collect();
            entries.sort_by_key(|e| {
                // path().is_dir() follows symlinks (file_type doesn't):
                // symlinked project dirs show up as directories.
                let is_dir = e.path().is_dir();
                (!is_dir, e.file_name())
            });
            for entry in entries {
                if out.len() >= MAX_TREE_ENTRIES {
                    *truncated = true;
                    return;
                }
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if runner::SKIP_DIR_NAMES.contains(&name.as_str()) {
                    continue;
                }
                let is_dir = path.is_dir();
                out.push((path.clone(), depth, is_dir));
                if is_dir {
                    walk(&path, depth + 1, out, truncated);
                }
            }
        }
        let root = self.project_dir.clone();
        let mut truncated = false;
        walk(&root, 0, &mut self.tree, &mut truncated);
        if truncated {
            self.log(format!(
                "project tree truncated at {MAX_TREE_ENTRIES} entries (huge folder — collapse or pick a subfolder)"
            ));
        }
    }

    fn term_print(&mut self, line: String) {
        self.term_lines.push_back(line);
        while self.term_lines.len() > self.settings.max_lines {
            self.term_lines.pop_front();
        }
    }

    fn reload_dtbase(&mut self) {
        let direct = self.sdk_root.join("sdkcmds.dtbase");
        let legacy = self.sdk_root.join("SDK/sdkcmds.dtbase");
        let path = if direct.exists() { direct } else { legacy };
        match dtbase::load(&path) {
            Ok(db) => {
                let (n, ok) = (db.records.len(), db.checksum_ok);
                self.db = Some(db);
                self.term_attached = true;
                self.term_print(format!(
                    "sdkcmds.dtbase attached: {n} commands, checksum {}",
                    if ok { "OK" } else { "MISMATCH" }
                ));
            }
            Err(e) => {
                self.term_attached = false;
                self.term_print(format!("attach failed: {e}"));
            }
        }
    }

    fn term_complete(&mut self) {
        if !self.term_attached {
            return;
        }
        let Some(db) = &self.db else { return };
        let cur = self.term_input.clone();
        let first = cur.split_whitespace().next().unwrap_or("").to_string();
        if first.is_empty() {
            return;
        }
        let cands: Vec<String> = db
            .records
            .iter()
            .map(|r| r.name.clone())
            .filter(|n| n.starts_with(&first) && n != &first)
            .collect();
        if cands.is_empty() {
            return;
        }
        if cands.len() == 1 {
            let rest = cur[first.len()..].to_string();
            self.term_input = format!("{}{}", cands[0], rest);
            return;
        }
        // Longest common prefix.
        let mut prefix = cands[0].clone();
        for c in &cands[1..] {
            while !c.starts_with(&prefix) {
                prefix.pop();
            }
        }
        if prefix.len() > first.len() {
            let rest = cur[first.len()..].to_string();
            self.term_input = format!("{prefix}{rest}");
        }
        self.term_print(format!("{first}… {}", cands.join("  ")));
    }

    fn run_terminal_line(&mut self, raw: &str) {
        let line = raw.trim();
        if line.is_empty() {
            return;
        }
        self.term_print(format!("aegis> {line}"));
        if self.term_history.last().map(|l| l.as_str() != line).unwrap_or(true) {
            self.term_history.push(line.to_string());
        }
        self.term_hist_idx = None;
        // Quote-aware splitting: `inspect "my file.apapplication"` works.
        let mut tokens: Vec<String> = runner::shell_words(line);
        if !tokens.is_empty() && tokens[0] == "aegis" {
            tokens.remove(0);
        }
        if tokens.is_empty() {
            self.term_print("type a command name, or 'help'".into());
            return;
        }
        match tokens[0].as_str() {
            "clear" => self.term_lines.clear(),
            "pair" => {
                self.term_print("OpenCode pairing: 1) binary found (panel shows version) 2) auth stored (Check auth) 3) optional model 4) Send test prompt".into());
                self.term_print("Use the AI ASSISTANT panel buttons — or run: opencode auth list".into());
            }
            "attach" | "reload" => self.reload_dtbase(),
            "detach" => {
                self.term_attached = false;
                self.term_print("sdkcmds.dtbase detached (registry help/completion off; raw aegis still works)".into());
            }
            "help" => {
                if !self.term_attached {
                    self.term_print("detached: attach sdkcmds.dtbase for registry help".into());
                } else if let Some(db) = &self.db {
                    match tokens.get(1) {
                        Some(topic) => match db.records.iter().find(|r| &r.name == topic) {
                            Some(r) => self.term_print(format!("{} [{}] -> {}\n  {}\n  usage: {}", r.name, r.category, r.target, r.desc, r.usage)),
                            None => self.term_print(format!("help: unknown topic {topic:?} (try: list)")),
                        },
                        None => {
                            self.term_print("aegis — commands (type `list` for all, `search <term>`, `which <cmd>`)".into());
                            self.term_print("external: doctor info build check inspect package test run clean docs compile zyrix sdk".into());
                        }
                    }
                }
            }
            "list" if self.term_attached => {
                if let Some(db) = &self.db {
                    let mut by_cat: BTreeMap<String, Vec<String>> = BTreeMap::new();
                    for r in &db.records {
                        by_cat.entry(r.category.clone()).or_default().push(format!("{} — {}", r.name, r.desc));
                    }
                    for (cat, items) in by_cat {
                        self.term_print(format!("[{cat}]"));
                        for item in items {
                            self.term_print(format!("  {item}"));
                        }
                    }
                }
            }
            "which" if self.term_attached => {
                let cmd = tokens.get(1).cloned().unwrap_or_default();
                match self.db.as_ref().and_then(|db| db.records.iter().find(|r| r.name == cmd)) {
                    Some(r) => self.term_print(format!("{} [{}] -> {} :: {}", r.name, r.category, r.target, r.usage)),
                    None => self.term_print(format!("which: {cmd:?} not in sdkcmds.dtbase")),
                }
            }
            "search" if self.term_attached => {
                let term = tokens.get(1).cloned().unwrap_or_default();
                let lines: Vec<String> = match &self.db {
                    Some(db) => db
                        .records
                        .iter()
                        .filter(|r| {
                            r.name.to_lowercase().contains(&term.to_lowercase())
                                || r.desc.to_lowercase().contains(&term.to_lowercase())
                                || r.category.to_lowercase().contains(&term.to_lowercase())
                        })
                        .map(|r| format!("{} — {}", r.name, r.desc))
                        .collect(),
                    None => Vec::new(),
                };
                if lines.is_empty() {
                    self.term_print(format!("search: no matches for {term:?}"));
                }
                for line in lines {
                    self.term_print(line);
                }
            }
            "list" | "search" | "which" => {
                self.term_print("detached: registry unavailable (type `attach`)".into());
            }
            _ => {
                if self.term_child.is_some() {
                    self.term_print("busy: a terminal command is already running".into());
                    return;
                }
                let mut cmd = Command::new(&self.aegis);
                cmd.args(&tokens).env("AEGIS_SDK_ROOT", &self.sdk_root);
                self.term_print(format!("$ aegis {}", tokens.join(" ")));
                match runner::spawn_streaming(cmd, self.term_tx.clone()) {
                    Some(child) => self.term_child = Some(child),
                    None => self.term_print(format!("failed to spawn {}", self.aegis.display())),
                }
            }
        }
    }

    fn ai_system(&mut self, text: String) {
        self.push_ai("system", text);
    }

    fn ai_connect_mcp(&mut self) {
        match assistant::spawn_mcp_server(&self.ai_cmd, &self.ai_tool, self.tx.clone()) {
            Ok((child, sender)) => {
                let _ = sender.send(assistant::tools_list_request());
                self.mcp_child = Some(child);
                self.mcp_tx = Some(sender);
                self.ai_system("MCP connecting… (initialize + tools/list sent)".into());
            }
            Err(e) => self.ai_system(format!("MCP connect failed: {e}")),
        }
    }

    fn pair_run(&mut self, kind: &str, mut args: Vec<String>) {
        if self.action_child.is_some() || self.pair_collect {
            self.ai_system("busy: another check/action is running".into());
            return;
        }
        let mut cmd = std::process::Command::new(&self.ai_cmd);
        cmd.current_dir(&self.project_dir);
        cmd.args(args.drain(..));
        self.pair_lines.clear();
        self.pair_kind = kind.to_string();
        self.pair_collect = true;
        match runner::spawn_streaming(cmd, self.tx.clone()) {
            Some(child) => self.action_child = Some(child),
            None => {
                self.pair_collect = false;
                self.ai_system(format!("failed to spawn {} (see step 1)", self.ai_cmd));
            }
        }
    }

    fn pair_check_version(&mut self) {
        self.pair_run("version", vec!["--version".to_string()]);
    }

    fn pair_check_auth(&mut self) {
        self.pair_run("auth", vec!["auth".to_string(), "list".to_string()]);
    }

    fn pair_send_test(&mut self) {
        let mut args = vec!["run".to_string()];
        if self.ai_auto {
            args.push("--auto".to_string());
        }
        if !self.ai_model.trim().is_empty() {
            args.push("--model".to_string());
            args.push(self.ai_model.trim().to_string());
        }
        args.push("Reply with exactly: STUDIO_OK".to_string());
        self.pair_run("test", args);
    }

    fn ai_send(&mut self) {
        let text = self.ai_input.trim().to_string();
        if text.is_empty() || self.ai_busy {
            return;
        }
        // Check before consuming the input: the old code cleared the
        // input and echoed the message, then reported busy and dropped it.
        if self.ai_mode != assistant::AiMode::Mcp && self.action_child.is_some() {
            self.ai_system("busy: another action is running".into());
            return;
        }
        self.ai_input.clear();
        self.push_ai("You", text.clone());
        match self.ai_mode {
            assistant::AiMode::OpenCode => {
                if self.action_child.is_some() {
                    self.ai_system("busy: another action is running".into());
                    return;
                }
                let mut cmd = std::process::Command::new(&self.ai_cmd);
                cmd.current_dir(&self.project_dir);
                cmd.arg("run");
                if self.ai_auto {
                    cmd.arg("--auto");
                }
                if !self.ai_model.trim().is_empty() {
                    cmd.args(["--model", self.ai_model.trim()]);
                }
                cmd.arg(&text);
                self.ai_pending.clear();
                self.ai_collect = true;
                self.ai_busy = true;
                match runner::spawn_streaming(cmd, self.tx.clone()) {
                    Some(child) => self.action_child = Some(child),
                    None => {
                        self.ai_busy = false;
                        self.ai_collect = false;
                        self.ai_pending.clear();
                        self.ai_system(format!("failed to spawn {} (install OpenCode or set STUDIO_OPENCODE_BIN)", self.ai_cmd));
                    }
                }
            }
            assistant::AiMode::Mcp => {
                let Some(tx) = &self.mcp_tx else {
                    self.ai_system("not connected: press Connect MCP first".into());
                    return;
                };
                let id = self.ai_next_id;
                self.ai_next_id += 1;
                self.ai_busy = true;
                if let Err(e) = tx.send(assistant::tools_call_request(&self.ai_tool, &text, id)) {
                    self.ai_busy = false;
                    self.ai_system(format!("MCP send failed (server gone?): {e} — reconnect with Connect MCP"));
                }
            }
            assistant::AiMode::Http => {
                if self.action_child.is_some() {
                    self.ai_system("busy: another action is running".into());
                    return;
                }
                // History for context (last 8 exchanges, roles mapped).
                let mut history: Vec<(String, String)> = self
                    .ai_messages
                    .iter()
                    .rev()
                    .take(16)
                    .map(|(role, text)| {
                        let r = if role == "You" { "user" } else if role == "assistant" { "assistant" } else { "system" };
                        (r.to_string(), text.clone())
                    })
                    .collect();
                history.reverse();
                let body = assistant::chat_request_body(&self.ai_model, &history);
                // Unique per request (pid alone collided across sends) and
                // deleted when the reply lands (see drain finalization).
                let body_path = std::env::temp_dir()
                    .join(format!("purple-ai-{}-{}.json", std::process::id(), self.ai_next_id));
                self.ai_next_id += 1;
                if std::fs::write(&body_path, &body).is_err() {
                    self.ai_system("failed to write request temp file".into());
                    return;
                }
                self.http_temp_file = Some(body_path.clone());
                let mut cmd = std::process::Command::new("curl");
                cmd.args(["-s", "-X", "POST"])
                    .arg(format!("{}/chat/completions", self.ai_endpoint.trim_end_matches('/')))
                    .args(["-H", "Content-Type: application/json"])
                    .arg("--data").arg(format!("@{}", body_path.display()));
                if let Ok(key) = std::env::var("OPENAI_API_KEY") {
                    if !key.is_empty() {
                        cmd.args(["-H", &format!("Authorization: Bearer {key}")]);
                    }
                }
                self.ai_pending.clear();
                self.ai_collect = true;
                self.ai_busy = true;
                match runner::spawn_streaming(cmd, self.tx.clone()) {
                    Some(child) => self.action_child = Some(child),
                    None => {
                        self.ai_busy = false;
                        self.ai_collect = false;
                        if let Some(f) = self.http_temp_file.take() {
                            let _ = std::fs::remove_file(f);
                        }
                        self.ai_system("failed to spawn curl (needed for HTTP mode)".into());
                    }
                }
            }
        }
    }

    fn start_watcher(&mut self) {
        if let Some(stop) = self.watcher_stop.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.watcher_stop = Some(runner::spawn_watcher(self.project_dir.clone(), self.tx.clone()));
        self.log(format!("watching project: {}", self.project_dir.display()));
    }

    fn open_file(&mut self, path: &Path) {
        if let Some(idx) = self.tabs.iter().position(|tab| tab.path == path) {
            self.active_tab = idx;
            return;
        }
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > MAX_OPEN_FILE_BYTES {
                self.log(format!(
                    "refusing to open {}: {} bytes (editor cap {MAX_OPEN_FILE_BYTES})",
                    path.display(),
                    meta.len()
                ));
                self.status = "file too large to open".into();
                return;
            }
        }
        match std::fs::read_to_string(path) {
            Ok(text) => {
                self.tabs.push(Tab { path: path.to_path_buf(), text, dirty: false, external_changed: false, deleted: false });
                self.active_tab = self.tabs.len() - 1;
                self.status = format!("opened {}", path.display());
            }
            Err(e) => self.log(format!("open {}: {e}", path.display())),
        }
    }

    fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active_tab = 0;
        } else if idx < self.active_tab {
            // Everything after the removed tab shifts left; follow it.
            self.active_tab -= 1;
        } else if idx == self.active_tab {
            self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        }
    }

    fn save_file(&mut self) {
        let Some(idx) = self.active_idx() else {
            self.log("no file open to save".into());
            return;
        };
        let (path, text) = {
            let tab = &self.tabs[idx];
            (tab.path.clone(), tab.text.clone())
        };
        // Atomic save: write a sibling temp file, then rename over the
        // target. A crash/power loss mid-write can no longer truncate
        // the original file to zero bytes.
        let tmp = path.with_file_name(format!(
            ".purple-studio-tmp-{}",
            std::process::id()
        ));
        let save_result = std::fs::write(&tmp, &text).and_then(|()| std::fs::rename(&tmp, &path));
        if save_result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        match save_result {
            Ok(()) => {
                if let Some(tab) = self.tabs.get_mut(idx) {
                    tab.dirty = false;
                    tab.deleted = false;
                    tab.external_changed = false;
                }
                self.status = format!("saved {}", path.display());
                self.log(format!("saved {}", path.display()));
            }
            Err(e) => self.log(format!("save {}: {e}", path.display())),
        }
    }

    /// Returns true only when the action actually spawned. Callers must
    /// not arm output collectors / pending-project switches on failure
    /// (the old code set them before spawning, so a busy rejection left
    /// stale flags that hijacked the *next* action's output).
    fn run_aegis(&mut self, args: &[&str], label: &str) -> bool {
        if self.action_child.is_some() {
            self.log("busy: an action is already running".into());
            return false;
        }
        self.log(format!("$ aegis {}", args.join(" ")));
        self.status = format!("running: {label}");
        let mut cmd = Command::new(&self.aegis);
        cmd.args(args).env("AEGIS_SDK_ROOT", &self.sdk_root);
        match runner::spawn_streaming(cmd, self.tx.clone()) {
            Some(child) => {
                self.action_child = Some(child);
                true
            }
            None => {
                self.status = "ready".to_string();
                self.log(format!("failed to spawn {}", self.aegis.display()));
                false
            }
        }
    }

    fn boot_devos(&mut self) {
        if self.qemu.is_some() {
            self.log("dev OS already running".into());
            return;
        }
        let Some(image) = runner::find_devos_image(&self.sdk_root) else {
            self.log(
                "dev image missing (dev-uefi.img) — run Compile first: it builds the dev OS \
                 (bundled/checkout devos; a read-only SDK copy is first copied to a writable \
                 cache). Or set AEGIS_DEVOS_IMAGE / PURPLE_STUDIO_SDK_ROOT."
                    .into(),
            );
            return;
        };
        self.log(format!("dev image: {}", image.display()));
        // "embedded" (auto/default) = QMP display rendered inside this
        // window; anything else is a legacy detached QEMU window.
        // The pre-embedded default "gtk,zoom-to-fit=on" migrates to
        // embedded (zoom-to-fit also caused the fullscreen hijack).
        let d = self.display.trim();
        let display_arg: String = if d.is_empty()
            || d == "auto"
            || d == "embedded"
            || d == "gtk,zoom-to-fit=on"
        {
            "embedded".to_string()
        } else {
            d.to_string()
        };
        let embedded = display_arg == "embedded";
        if embedded && d != "embedded" {
            // Migrate legacy persisted values (e.g. gtk,zoom-to-fit=on).
            self.display = "embedded".to_string();
        }
        self.log(format!(
            "booting Dev OS in QEMU (display={}, memory={}) …",
            display_arg, self.memory
        ));
        if embedded {
            self.log("display is embedded in the Dev OS tab; serial pane: `zyrix list` → `zyrix install <id>` → `launch <id>` (unsigned allowed)".into());
        } else {
            self.log("in Serial pane: type `zyrix list`, `zyrix install <id>`, `launch <id>`".into());
        }
        match runner::boot_devos(&image, &display_arg, &self.memory, self.tx.clone()) {
            Ok(session) => {
                self.log(format!("QEMU serial on 127.0.0.1:{}", session.serial_port));
                self.status = "Dev OS running in QEMU".into();
                if let Some(fb) = &session.fb {
                    self.qemu_fb = Some(fb.clone());
                    self.show_display = true;
                    self.fb_seen_version = 0;
                }
                self.qemu = Some(session);
            }
            Err(e) => self.log(format!("boot failed: {e}")),
        }
    }

    fn stop_devos(&mut self) {
        if let Some(mut q) = self.qemu.take() {
            let _ = q.child.kill();
            self.log("QEMU stopped".into());
            self.status = "ready".into();
        }
        self.qemu_fb = None;
        self.fb_texture = None;
        self.show_display = false;
        self.display_focused = false;
        self.display_last = None;
    }

    fn clear_qemu_display_state(&mut self) {
        self.qemu_fb = None;
        self.fb_texture = None;
        self.show_display = false;
        self.display_focused = false;
        self.display_last = None;
    }

    /// Finalize a finished action once its output has fully drained:
    /// settle collectors (AI/pair/inspector), clean the HTTP temp file,
    /// and open a just-created project.
    fn finish_action(&mut self, status: std::process::ExitStatus) {
        self.status = format!("done ({status})");
        self.log(format!("[aegis exited: {status}]"));
        self.insp_collect = false;
        if self.ai_collect {
            self.ai_collect = false;
            self.ai_busy = false;
            let reply = if self.ai_mode == assistant::AiMode::Http {
                let joined = self.ai_pending.join("\n");
                assistant::extract_chat_content(&joined).unwrap_or(joined)
            } else {
                self.ai_pending.join("\n")
            };
            let reply = reply.trim().to_string();
            self.push_ai("assistant", if reply.is_empty() { "(no output)".to_string() } else { reply });
            self.ai_pending.clear();
            if let Some(f) = self.http_temp_file.take() {
                let _ = std::fs::remove_file(f);
            }
        }
        if self.pair_collect {
            self.pair_collect = false;
            match self.pair_kind.as_str() {
                "version" => {
                    self.pair_version = self.pair_lines.first().cloned().unwrap_or_default();
                }
                "auth" => {
                    // `opencode auth list` exits 0 and prints lines containing "stored".
                    self.pair_auth = Some(pair_auth_ok(status.success(), &self.pair_lines));
                    for l in self.pair_lines.clone() {
                        self.push_ai("system", l);
                    }
                }
                "test" => {
                    let joined = self.pair_lines.join("\n");
                    self.pair_tested = Some(pair_test_ok(status.success(), &joined));
                    let verdict = if self.pair_tested == Some(true) { "OK (STUDIO_OK received)" } else { "FAILED (see Output pane / opencode run manually)" };
                    self.push_ai("system", format!("pair test prompt -> {verdict}"));
                }
                _ => {}
            }
            self.pair_lines.clear();
        }
        if let Some(dest) = self.pending_new.take() {
            self.set_project_dir(dest);
            self.log("new project opened".into());
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::Line(l) => {
                    if self.pair_collect {
                        self.pair_lines.push(l);
                    } else if self.ai_collect {
                        self.ai_pending.push(l);
                    } else if self.insp_collect {
                        self.insp_lines.push(l);
                    } else {
                        self.log(l);
                    }
                }
                UiEvent::FsChanged(paths) => {
                    let mut messages: Vec<String> = Vec::new();
                    for path in &paths {
                        if let Some(tab) = self.tabs.iter_mut().find(|tb| &tb.path == path) {
                            if tab.dirty {
                                tab.external_changed = true;
                                messages.push(format!("changed on disk (your unsaved edits kept): {}", path.display()));
                            } else {
                                match std::fs::read_to_string(path) {
                                    Ok(text) => {
                                        tab.text = text;
                                        tab.deleted = false;
                                        messages.push(format!("reloaded: {}", path.display()));
                                    }
                                    Err(e) => messages.push(format!("reload {}: {e}", path.display())),
                                }
                            }
                        }
                    }
                    for m in messages {
                        self.log(m);
                    }
                    self.refresh_tree();
                }
                UiEvent::FsDeleted(paths) => {
                    for path in &paths {
                        if let Some(tab) = self.tabs.iter_mut().find(|tb| &tb.path == path) {
                            tab.deleted = true;
                        }
                    }
                    self.log(format!("deleted on disk: {}", paths.first().map(|p| p.display().to_string()).unwrap_or_default()));
                    self.refresh_tree();
                }
                UiEvent::AiLine(l) => self.ai_system(l),
                UiEvent::AiDone(text) => {
                    self.push_ai("assistant", text);
                    self.ai_busy = false;
                }
                UiEvent::SerialLine(l) => {
                    let watched = self.watch_patterns.iter().any(|w| !w.is_empty() && l.contains(w.as_str()));
                    let shown = if watched { format!(">>WATCH {l}") } else { l };
                    self.serial_output.push_back(shown);
                    while self.serial_output.len() > self.settings.max_lines {
                        self.serial_output.pop_front();
                    }
                }
            }
        }
        while let Ok(ev) = self.term_rx.try_recv() {
            match ev {
                UiEvent::Line(l) | UiEvent::SerialLine(l) => self.term_print(l),
                UiEvent::AiLine(l) => self.term_print(l),
                UiEvent::AiDone(text) => self.term_print(text),
                UiEvent::FsChanged(_) | UiEvent::FsDeleted(_) => {}
            }
        }
        if let Some(child) = self.term_child.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                self.term_child = None;
                self.term_print(format!("[exit {status}]"));
            }
        }
        // Action-exit grace: the child may exit while its output threads
        // still hold unread lines in the channel. Keep the collectors
        // armed for a couple of frames (drained at the top of this fn)
        // before finalizing, or replies/pair results get truncated or
        // misrouted into the plain log.
        if self.action_exit.is_none() {
            if let Some(child) = self.action_child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    self.action_exit = Some((status, 2));
                }
            }
        }
        if let Some((status, grace)) = self.action_exit.take() {
            if grace <= 1 {
                self.action_child = None;
                self.finish_action(status);
            } else {
                self.action_exit = Some((status, grace - 1));
            }
        }
        if let Some(q) = self.qemu.as_mut() {
            if let Ok(Some(status)) = q.child.try_wait() {
                self.qemu = None;
                self.clear_qemu_display_state();
                self.status = "Dev OS exited".into();
                self.log(format!("[qemu exited: {status}]"));
            }
        }
    }
}

impl StudioApp {
    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.themed {
            return;
        }
        self.themed = true;
        // Logo palette: crystal pink -> violet -> cyan on near-black.
        let accent_dim = egui::Color32::from_rgb(124, 58, 237);
        let neon_pink = egui::Color32::from_rgb(255, 92, 196);
        let neon_cyan = egui::Color32::from_rgb(96, 205, 255);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(10, 6, 20);
        visuals.window_fill = egui::Color32::from_rgb(19, 12, 38);
        visuals.faint_bg_color = egui::Color32::from_rgb(27, 17, 54);
        visuals.extreme_bg_color = egui::Color32::from_rgb(6, 3, 14);
        visuals.hyperlink_color = neon_cyan;
        visuals.selection.bg_fill = egui::Color32::from_rgba_unmultiplied(255, 92, 196, 90);
        visuals.selection.stroke = egui::Stroke::new(1.0_f32, neon_pink);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(34, 22, 69);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(23, 14, 48);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(48, 30, 96);
        visuals.widgets.active.bg_fill = accent_dim;
        visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(52, 36, 110));
        for w in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
            w.rounding = egui::Rounding::same(9.0);
            w.expansion = 2.5;
        }
        visuals.window_rounding = egui::Rounding::same(14.0);
        visuals.menu_rounding = egui::Rounding::same(10.0);
        ctx.set_visuals(visuals);
        let mut spacing = (*ctx.style()).spacing.clone();
        spacing.item_spacing = egui::vec2(10.0, 7.0);
        spacing.button_padding = egui::vec2(12.0, 6.0);
        spacing.window_margin = egui::Margin::same(14.0);
        spacing.indent = 14.0;
        spacing.scroll = egui::style::ScrollStyle {
            floating: true,
            bar_width: 10.0,
            handle_min_length: 28.0,
            floating_width: 5.0,
            ..Default::default()
        };
        let mut style = (*ctx.style()).clone();
        style.spacing = spacing;
        ctx.set_style(style);
    }

    /// ⚙ Window settings: size (typed, drag, presets), fullscreen,
    /// maximize, UI zoom, QEMU display/memory auto-detection, log caps.
    /// Everything here persists to the config file — no hardcodes.
    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let accent = egui::Color32::from_rgb(139, 92, 246);
        let muted = egui::Color32::from_rgb(165, 155, 190);
        let mut apply_size: Option<egui::Vec2> = None;
        let mut apply_fullscreen: Option<bool> = None;
        let mut apply_maximized: Option<bool> = None;
        let mut open = true;
        egui::Window::new("Window & QEMU settings")
            .open(&mut open)
            .resizable(true)
            .default_width(440.0)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new("WINDOW").strong().color(accent));
                ui.horizontal(|ui| {
                    ui.label("Width");
                    ui.add(
                        egui::DragValue::new(&mut self.settings.window_width)
                            .speed(1.0)
                            .range(config::MIN_WINDOW_WIDTH..=7680.0),
                    );
                    ui.label("Height");
                    ui.add(
                        egui::DragValue::new(&mut self.settings.window_height)
                            .speed(1.0)
                            .range(config::MIN_WINDOW_HEIGHT..=4320.0),
                    );
                });
                ui.horizontal(|ui| {
                    for (w, h) in [(1280.0, 720.0), (1500.0, 950.0), (1920.0, 1080.0), (800.0, 600.0)] {
                        if ui.small_button(format!("{w:.0}×{h:.0}")).clicked() {
                            self.settings.window_width = w;
                            self.settings.window_height = h;
                            apply_size = Some(egui::vec2(w, h));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("Apply size").clicked() {
                        apply_size = Some(egui::vec2(self.settings.window_width, self.settings.window_height));
                    }
                    let mut fs = self.fullscreen;
                    if ui.checkbox(&mut fs, "Fullscreen").changed() {
                        apply_fullscreen = Some(fs);
                    }
                    let mut mx = self.settings.maximized;
                    if ui.checkbox(&mut mx, "Maximized").changed() {
                        apply_maximized = Some(mx);
                    }
                });
                let mut zoom = self.settings.zoom;
                if ui.add(egui::Slider::new(&mut zoom, 0.75..=1.75).text("UI zoom")).changed() {
                    self.settings.zoom = zoom;
                    ctx.set_pixels_per_point(zoom);
                }
                ui.label(
                    egui::RichText::new("Size/zoom/display/memory/project are saved and restored next launch.")
                        .size(11.0)
                        .color(muted),
                );
                ui.separator();
                ui.label(egui::RichText::new("QEMU (Dev OS boot)").strong().color(accent));
                ui.horizontal(|ui| {
                    ui.label("display");
                    ui.add(egui::TextEdit::singleline(&mut self.display).desired_width(190.0));
                    if ui.small_button("Auto").on_hover_text("Detect from installed QEMU + this session").clicked() {
                        let has_display = std::env::var_os("WAYLAND_DISPLAY").is_some()
                            || std::env::var_os("DISPLAY").is_some();
                        self.display = runner::choose_display_backend(&self.qemu_backends, has_display);
                    }
                });
                ui.label(
                    egui::RichText::new(format!(
                        "detected backends: {}",
                        if self.qemu_backends.is_empty() {
                            "none (qemu-system-x86_64 not found?)".to_string()
                        } else {
                            self.qemu_backends.join(", ")
                        }
                    ))
                    .size(11.0)
                    .color(muted),
                );
                ui.horizontal(|ui| {
                    ui.label("memory");
                    ui.add(egui::TextEdit::singleline(&mut self.memory).desired_width(100.0));
                    if ui.small_button("Auto").on_hover_text("Size from this machine's RAM (/proc/meminfo)").clicked() {
                        self.memory = config::detect_memory_label();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("log lines kept");
                    ui.add(
                        egui::DragValue::new(&mut self.settings.max_lines)
                            .speed(50.0)
                            .range(100..=100_000),
                    );
                });
                ui.separator();
                ui.label(
                    egui::RichText::new(format!("config: {}", config::config_path().display()))
                        .size(11.0)
                        .color(muted),
                );
                if ui.button("Save settings").clicked() {
                    self.persist_settings();
                    self.log("settings saved".into());
                }
            });
        self.show_settings = open;
        if let Some(sz) = apply_size {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(sz));
            self.settings.window_width = sz.x;
            self.settings.window_height = sz.y;
            self.persist_settings();
        }
        if let Some(fs) = apply_fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fs));
            self.fullscreen = fs;
            self.persist_settings();
        }
        if let Some(mx) = apply_maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(mx));
            self.settings.maximized = mx;
            self.persist_settings();
        }
        // Enforce a shrunk log cap immediately.
        while self.output.len() > self.settings.max_lines {
            self.output.pop_front();
        }
        while self.term_lines.len() > self.settings.max_lines {
            self.term_lines.pop_front();
        }
        while self.serial_output.len() > self.settings.max_lines {
            self.serial_output.pop_front();
        }
    }

    /// Built-in folder/file browser (fallback when the platform has no
    /// native dialog). Lists the real files in each folder — the same
    /// view the KDE dialog would show, inside the app.
    fn folder_browser_window(&mut self, ctx: &egui::Context) {
        let Some(mut browser) = self.browser.clone() else { return };
        let mut open = true;
        let mut cancelled = false;
        let mut chosen_folder: Option<PathBuf> = None;
        let mut chosen_file: Option<PathBuf> = None;
        let title = match browser.mode {
            dialog::BrowserMode::Folder => "Open folder — built-in browser",
            dialog::BrowserMode::File => "Open file — built-in browser",
        };
        egui::Window::new(title)
            .open(&mut open)
            .resizable(true)
            .default_width(560.0)
            .default_height(440.0)
            .show(ctx, |ui| {
                let mut dir_text = browser.dir.display().to_string();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut dir_text)
                        .desired_width(ui.available_width() * 0.92)
                        .hint_text("Folder path (Enter to jump)"),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let p = PathBuf::from(dir_text.trim());
                    if p.is_dir() {
                        browser.dir = p;
                    }
                }
                ui.horizontal(|ui| {
                    if ui.small_button("⬆ Up").clicked() {
                        if let Some(p) = browser.parent() {
                            browser.dir = p;
                        }
                    }
                    if ui.small_button("Home").clicked() {
                        browser.dir = dialog::home_dir();
                    }
                    if ui.small_button("Documents").clicked() {
                        browser.dir = dialog::user_dir("DOCUMENTS");
                    }
                    if ui.small_button("Downloads").clicked() {
                        browser.dir = dialog::user_dir("DOWNLOAD");
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Filter");
                    ui.add(
                        egui::TextEdit::singleline(&mut browser.filter)
                            .desired_width(ui.available_width() * 0.5)
                            .hint_text("name contains…"),
                    );
                    ui.checkbox(&mut browser.show_hidden, "show hidden");
                });
                ui.separator();
                let entries = browser.entries();
                egui::ScrollArea::vertical().id_salt("folder-browser").show(ui, |ui| {
                    for e in &entries {
                        if e.is_dir {
                            if ui.selectable_label(false, egui::RichText::new(format!("📁 {}", e.name)).strong()).clicked() {
                                browser.dir = e.path.clone();
                            }
                        } else {
                            let sz = e.size.map(dialog::format_size).unwrap_or_default();
                            if ui
                                .selectable_label(false, egui::RichText::new(format!("   {} ({sz})", e.name)).monospace())
                                .clicked()
                            {
                                chosen_file = Some(e.path.clone());
                            }
                        }
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    match browser.mode {
                        dialog::BrowserMode::Folder => {
                            if ui.add(egui::Button::new("Select this folder").fill(egui::Color32::from_rgb(139, 92, 246))).clicked() {
                                chosen_folder = Some(browser.dir.clone());
                            }
                        }
                        dialog::BrowserMode::File => {
                            ui.label(egui::RichText::new("Click a file above to choose it").color(egui::Color32::from_rgb(165, 155, 190)));
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
                ui.label(format!("folder: {}", browser.dir.display()));
            });
        if cancelled {
            open = false;
        }
        if !open {
            self.browser = None;
            return;
        }
        if let Some(p) = chosen_folder {
            self.browser = None;
            self.log(format!("folder selected: {}", p.display()));
            self.set_project_dir(p);
            return;
        }
        if let Some(p) = chosen_file {
            let mode = browser.mode;
            self.browser = None;
            match mode {
                dialog::BrowserMode::File => {
                    self.insp_path = p.display().to_string();
                    self.log(format!("selected file {}", p.display()));
                }
                dialog::BrowserMode::Folder => self.open_file(&p),
            }
            return;
        }
        self.browser = Some(browser);
    }

    /// Embedded Dev OS display: QMP screendump frames rendered in-app
    /// (no detached QEMU window). Click to focus; keyboard and mouse
    /// are forwarded to the guest over QMP input-send-event (relative
    /// mouse — deltas from the last sent position). Serial pane in
    /// parallel remains the zyrix control channel.
    fn display_view(&mut self, ui: &mut egui::Ui) {
        let was_focused = self.display_focused;
        let Some(fb_arc) = self.qemu_fb.clone() else {
            ui.label("no embedded display (boot the Dev OS first)");
            return;
        };
        // Read dims/version first; clone the 3 MB pixel buffer ONLY
        // when the frame actually changed (the old code cloned it
        // every frame before checking — ~180 MB/s of memcpy).
        let (w, h, version) = {
            let fb = fb_arc.lock().unwrap_or_else(|e| e.into_inner());
            (fb.width, fb.height, fb.version)
        };
        if w == 0 || h == 0 {
            ui.label("waiting for the first frame from QEMU…");
            return;
        }
        let need = (w as usize) * (h as usize) * 4;
        let pixels: Vec<u8> = if self.fb_texture.is_none() || version != self.fb_seen_version {
            fb_arc.lock().unwrap_or_else(|e| e.into_inner()).pixels.clone()
        } else {
            Vec::new()
        };
        if pixels.len() >= need && (self.fb_texture.is_none() || version != self.fb_seen_version) {
            let image =
                egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels[..need]);
            match &mut self.fb_texture {
                Some(tex) => tex.set(image, egui::TextureOptions::default()),
                None => {
                    self.fb_texture =
                        Some(ui.ctx().load_texture("devos-fb", image, egui::TextureOptions::default()));
                }
            }
            self.fb_seen_version = version;
        }
        // No auto-resize: native 1:1 pixels in a scroll area by
        // default (the image never changes size on its own; scroll if
        // the window is smaller). "Fit" is an explicit opt-in toggle.
        ui.horizontal(|ui| {
            if ui.selectable_label(!self.display_fit, "1:1 native").clicked() {
                self.display_fit = false;
            }
            if ui.selectable_label(self.display_fit, "Fit").clicked() {
                self.display_fit = true;
            }
            let hint = if self.display_focused {
                "keyboard/mouse → guest (Esc or click outside to release)"
            } else {
                "click display to focus — keyboard/mouse forwarded to guest · serial pane: zyrix list / install / launch"
            };
            ui.label(
                egui::RichText::new(hint)
                    .size(11.0)
                    .color(egui::Color32::from_rgb(165, 155, 190)),
            );
        });
        let avail = ui.available_size();
        let sized = if self.display_fit {
            let scale = (avail.x / w as f32)
                .min(((avail.y - 4.0).max(60.0)) / h as f32)
                .max(0.01);
            egui::vec2(w as f32 * scale, h as f32 * scale)
        } else {
            egui::vec2(w as f32, h as f32)
        };
        let tex_id = self.fb_texture.as_ref().map(|t| t.id());
        let display_tx = self.qemu.as_ref().and_then(|q| q.display_tx.clone());
        egui::ScrollArea::both()
            .id_salt("devos-display-scroll")
            .show(ui, |ui| {
                let (rect, resp) = ui.allocate_exact_size(sized, egui::Sense::click_and_drag());
                if let Some(id) = tex_id {
                    ui.painter().image(
                        id,
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                }
                if self.display_focused {
                    ui.painter().rect_stroke(
                        rect,
                        egui::Rounding::same(2.0),
                        egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(139, 92, 246)),
                    );
                }
                if resp.clicked() || resp.drag_started() {
                    resp.request_focus();
                    self.display_focused = true;
                }
                if let Some(tx) = &display_tx {
                    // Relative mouse movement from hover position deltas.
                    if let Some(p) = resp.hover_pos() {
                        if rect.width() > 0.0 && rect.height() > 0.0 {
                            let gx = (((p.x - rect.min.x) / rect.width()) * w as f32) as i32;
                            let gy = (((p.y - rect.min.y) / rect.height()) * h as f32) as i32;
                            let gx = gx.clamp(0, w as i32 - 1);
                            let gy = gy.clamp(0, h as i32 - 1);
                            if let Some((lx, ly)) = self.display_last {
                                let (dx, dy) = (gx - lx, gy - ly);
                                if dx != 0 || dy != 0 {
                                    let _ = tx.send(runner::DisplayInput::MouseMove { dx, dy });
                                }
                            }
                            self.display_last = Some((gx, gy));
                        }
                    }
                    // Clicks, wheel, keys from this frame's egui events.
                    let events = ui.input(|i| i.events.clone());
                    // Explicit guest-focus tracking: egui widget focus
                    // (resp.has_focus) never engages for a click/drag
                    // sense allocated rect, which silently ate every
                    // keystroke. Press inside = focus, outside = release.
                    for ev in &events {
                        if let egui::Event::PointerButton { pos, pressed: true, .. } = ev {
                            self.display_focused = rect.contains(*pos);
                        }
                    }
                    // Cursor sync on focus gain (relative mouse): slam
                    // the guest cursor to the origin, then host deltas
                    // land it exactly under the host pointer (the guest
                    // cursor starts at screen center, the host's doesn't).
                    if self.display_focused && !was_focused {
                        let _ = tx.send(runner::DisplayInput::MouseMove { dx: -10000, dy: -10000 });
                        self.display_last = Some((0, 0));
                    }
                    for ev in &events {
                        match ev {
                            egui::Event::PointerButton { pos, button, pressed, .. } if rect.contains(*pos) => {
                                let name = match button {
                                    egui::PointerButton::Primary => "left",
                                    egui::PointerButton::Secondary => "right",
                                    egui::PointerButton::Middle => "middle",
                                    _ => continue,
                                };
                                let _ = tx.send(runner::DisplayInput::MouseButton {
                                    button: name,
                                    down: *pressed,
                                });
                            }
                            egui::Event::MouseWheel { delta, .. } if resp.hovered() => {
                                let (btn, down) = if delta.y > 1.0 {
                                    ("wheel-up", true)
                                } else if delta.y < -1.0 {
                                    ("wheel-down", true)
                                } else {
                                    continue;
                                };
                                let _ = tx.send(runner::DisplayInput::MouseButton { button: btn, down });
                                let _ = tx.send(runner::DisplayInput::MouseButton { button: btn, down: false });
                            }
                            _ => {}
                        }
                    }
                    if self.display_focused {
                        for ev in &events {
                            if let egui::Event::Key { key, pressed, .. } = ev {
                                if *key == egui::Key::Escape && *pressed {
                                    // Esc releases the guest keyboard to Studio.
                                    self.display_focused = false;
                                    continue;
                                }
                                if let Some(qcode) = qcode_for_key(*key) {
                                    let _ = tx.send(runner::DisplayInput::Key {
                                        qcode: qcode.to_string(),
                                        down: *pressed,
                                    });
                                }
                            }
                        }
                        // Modifier transitions (egui reports them via state).
                        let mods = ui.input(|i| i.modifiers);
                        for (was, now, q) in [
                            (self.prev_mods.shift, mods.shift, "shift_l"),
                            (self.prev_mods.ctrl, mods.ctrl, "ctrl_l"),
                            (self.prev_mods.alt, mods.alt, "alt_l"),
                        ] {
                            if was != now {
                                let _ = tx.send(runner::DisplayInput::Key {
                                    qcode: q.to_string(),
                                    down: now,
                                });
                            }
                        }
                        self.prev_mods = mods;
                    }
                }
            });
    }

    fn ensure_logo_texture(&mut self, ctx: &egui::Context) {
        if self.logo_texture.is_some() {
            return;
        }
        let decoded = image::ImageReader::with_format(
            std::io::Cursor::new(LOGO_PNG),
            image::ImageFormat::Png,
        )
        .decode();
        if let Ok(img) = decoded {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let image =
                egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            self.logo_texture = Some(ctx.load_texture(
                "purple-logo",
                image,
                egui::TextureOptions::default(),
            ));
        }
    }

    /// Cinematic splash: full-screen logo reveal (fade-in, scale-settle,
    /// breathing glow halo, gradient progress) for SPLASH_DURATION,
    /// then fades out. Click/keypress skips. Rendered last (Foreground
    /// area) so it covers the already-live UI underneath.
    fn splash_overlay(&mut self, ctx: &egui::Context) {
        if self.splash_done {
            return;
        }
        let elapsed = self.splash_started.elapsed().as_secs_f32();
        let skip = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::PointerButton { pressed: true, .. }
                        | egui::Event::Key { pressed: true, .. }
                )
            })
        });
        if elapsed >= SPLASH_DURATION || skip {
            self.splash_done = true;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        self.ensure_logo_texture(ctx);
        let screen = ctx.input(|i| i.screen_rect);
        let t = (elapsed / SPLASH_DURATION).clamp(0.0, 1.0);
        let fade_in = (elapsed / 0.5).clamp(0.0, 1.0);
        let fade_out = ((SPLASH_DURATION - elapsed) / 0.6).clamp(0.0, 1.0);
        let alpha = (fade_in * fade_out).min(1.0);
        let ease = 1.0 - (1.0 - (elapsed / 0.9).clamp(0.0, 1.0)).powi(3);
        let breathe = 1.0 + 0.015 * (elapsed * 1.4).sin();
        let scale = (0.88 + 0.12 * ease) * breathe;
        let tex_id = self.logo_texture.as_ref().map(|t| t.id());
        let tex_size = self.logo_texture.as_ref().map(|t| t.size());
        egui::Area::new(egui::Id::new("cinematic-splash"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
                let p = ui.painter();
                let a255 = (255.0 * alpha) as u8;
                p.rect_filled(
                    screen,
                    egui::Rounding::ZERO,
                    egui::Color32::from_black_alpha((242.0 * alpha) as u8),
                );
                if let (Some(id), Some(ts)) = (tex_id, tex_size) {
                    let aspect = ts[1] as f32 / ts[0].max(1) as f32;
                    let mut wdt = (screen.width() * 0.40).min(540.0) * scale;
                    let mut hgt = wdt * aspect;
                    let max_h = screen.height() * 0.62;
                    if hgt > max_h {
                        hgt = max_h;
                        wdt = hgt / aspect;
                    }
                    let rect = egui::Rect::from_center_size(
                        screen.center() + egui::vec2(0.0, -screen.height() * 0.05),
                        egui::vec2(wdt, hgt),
                    );
                    // Breathing glow halo behind the crystal.
                    for i in (1..=3u32).rev() {
                        let grow = i as f32 * 16.0 * (1.0 + 0.08 * (elapsed * 2.2).sin());
                        p.rect_filled(
                            rect.expand(grow),
                            egui::Rounding::same(24.0),
                            egui::Color32::from_rgba_unmultiplied(150, 90, 240, (22.0 * alpha) as u8),
                        );
                    }
                    p.image(
                        id,
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, a255),
                    );
                }
                // Gradient progress bar: pink -> violet -> cyan.
                let bar_w = 280.0;
                let bar_h = 4.0;
                let bar_rect = egui::Rect::from_center_size(
                    screen.center() + egui::vec2(0.0, screen.height() * 0.30),
                    egui::vec2(bar_w, bar_h),
                );
                p.rect_filled(
                    bar_rect,
                    egui::Rounding::same(2.0),
                    egui::Color32::from_rgba_unmultiplied(70, 50, 120, (200.0 * alpha) as u8),
                );
                let fill_w = bar_w * t;
                let segs = 36u32;
                for i in 0..segs {
                    let f = i as f32 / segs as f32;
                    let seg_x = f * bar_w;
                    if seg_x >= fill_w {
                        break;
                    }
                    let seg_w = (bar_w / segs as f32).min(fill_w - seg_x);
                    let (r, g, b) = if f < 0.5 {
                        let k = f * 2.0;
                        (
                            (255.0 + (139.0 - 255.0) * k) as u8,
                            (92.0 + (92.0 - 92.0) * k) as u8,
                            (196.0 + (246.0 - 196.0) * k) as u8,
                        )
                    } else {
                        let k = (f - 0.5) * 2.0;
                        (
                            (139.0 + (84.0 - 139.0) * k) as u8,
                            (92.0 + (205.0 - 92.0) * k) as u8,
                            (246.0 + (255.0 - 246.0) * k) as u8,
                        )
                    };
                    p.rect_filled(
                        egui::Rect::from_min_size(
                            bar_rect.min + egui::vec2(seg_x, 0.0),
                            egui::vec2(seg_w, bar_h),
                        ),
                        egui::Rounding::same(2.0),
                        egui::Color32::from_rgba_unmultiplied(r, g, b, a255),
                    );
                }
                p.text(
                    bar_rect.center() + egui::vec2(0.0, 24.0),
                    egui::Align2::CENTER_TOP,
                    "INITIALIZING SDK WORKPLACE",
                    egui::FontId::proportional(12.0),
                    egui::Color32::from_rgba_unmultiplied(190, 170, 240, a255),
                );
            });
    }

    fn confirm_close_window(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.confirm_close else { return };
        let Some(tab) = self.tabs.get(idx) else {
            self.confirm_close = None;
            return;
        };
        if !tab.dirty {
            self.confirm_close = None;
            return;
        }
        let name = tab
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| tab.path.display().to_string());
        let mut discard = false;
        let mut keep = false;
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!("{name} has unsaved changes. Close it anyway?"));
                ui.horizontal(|ui| {
                    if ui.button("Discard changes").clicked() {
                        discard = true;
                    }
                    if ui.button("Keep editing").clicked() {
                        keep = true;
                    }
                });
            });
        if discard {
            self.confirm_close = None;
            self.close_tab(idx);
        } else if keep {
            self.confirm_close = None;
        }
    }

    pub(crate) fn ui(&mut self, ctx: &egui::Context) {
        self.apply_theme(ctx);
        self.ensure_logo_texture(ctx);
        self.drain_events();
        self.poll_dialog();
        if !self.zoom_applied {
            ctx.set_pixels_per_point(self.settings.zoom);
            self.zoom_applied = true;
        }
        // Keyboard: Ctrl+O = native folder dialog, Ctrl+, = settings.
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::O)) {
            self.open_folder_dialog();
        }
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Comma)) {
            self.show_settings = !self.show_settings;
        }
        self.settings_window(ctx);
        self.folder_browser_window(ctx);
        self.confirm_close_window(ctx);
        // Publish display visibility for the QMP screendump loop
        // (it only renders while the display tab is on screen).
        if let Some(fb) = &self.qemu_fb {
            if let Ok(mut f) = fb.lock() {
                f.visible = self.show_display;
            }
        }
        // No auto-resize, ever: the window size is set ONCE at startup
        // (below) from settings and then left entirely alone — no
        // tracking of WM resizes into settings, no programmatic sizing
        // afterwards. Size changes happen only when the user drags a
        // corner themselves or presses Apply in Window settings.
        if self.startup_resize_attempts > 0 {
            self.startup_resize_attempts -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                self.settings.window_width,
                self.settings.window_height,
            )));
            // Stop as soon as the WM cooperates; otherwise give up
            // after ~3 s and never resize programmatically again.
            let (mx, rect) = ctx.input(|i| (i.viewport().maximized, i.viewport().inner_rect));
            if mx == Some(false) {
                if let Some(r) = rect {
                    if (r.width() - self.settings.window_width).abs() < 2.0
                        && (r.height() - self.settings.window_height).abs() < 2.0
                    {
                        self.startup_resize_attempts = 0;
                    }
                }
            }
        }
        if self.action_child.is_some()
            || self.term_child.is_some()
            || self.qemu.is_some()
            || self.dialog_rx.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let accent = egui::Color32::from_rgb(139, 92, 246);
        let muted = egui::Color32::from_rgb(165, 155, 190);

        // ── Top bar ────────────────────────────────────────────────
        egui::TopBottomPanel::top("top")
            .frame(egui::Frame::default().fill(egui::Color32::from_rgb(30, 24, 48)).inner_margin(egui::Margin::symmetric(12.0, 8.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(tex) = &self.logo_texture {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
                        ui.painter().image(
                            tex.id(),
                            rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                    ui.label(egui::RichText::new("Purple ").size(21.0).strong().color(egui::Color32::from_rgb(255, 92, 196)));
                    ui.label(egui::RichText::new("Studio").size(21.0).strong().color(egui::Color32::from_rgb(96, 205, 255)));
                    ui.label(egui::RichText::new("Aegis64 / PurpleOS SDK").color(muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.memory).desired_width(80.0))
                            .on_hover_text("QEMU -m value (Window settings: auto-detect)");
                        ui.label("mem");
                        ui.add(egui::TextEdit::singleline(&mut self.display).desired_width(170.0))
                            .on_hover_text("QEMU -display value (gtk|sdl|none|vnc=:0) — auto-detected in Window settings");
                        ui.label("display");
                        if self.qemu.is_some() {
                            if ui.add(egui::Button::new("Stop QEMU").fill(egui::Color32::from_rgb(160, 50, 70))).clicked() {
                                self.stop_devos();
                            }
                        } else if ui.add(egui::Button::new("▶ Boot Dev OS").fill(accent)).clicked() {
                            self.boot_devos();
                        }
                        if ui.button("Refresh").clicked() {
                            self.refresh_tree();
                        }
                        {
                            let mut ob = egui::Button::new("Output");
                            if self.show_consoles {
                                ob = ob.fill(accent);
                            }
                            if ui.add(ob).on_hover_text("Show/hide the OUTPUT + DEV OS SERIAL consoles").clicked() {
                                self.show_consoles = !self.show_consoles;
                                self.persist_settings();
                            }
                        }
                        if ui.button("⚙ Window").on_hover_text("Window size, presets, fullscreen, zoom, QEMU display/memory (Ctrl+,)").clicked() {
                            self.show_settings = !self.show_settings;
                        }
                        if ui.button("Doctor").clicked() {
                            self.run_aegis(&["doctor"], "doctor");
                        }
                    });
                });
            });

        // ── Status bar ─────────────────────────────────────────────
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::default().fill(egui::Color32::from_rgb(26, 21, 40)).inner_margin(egui::Margin::symmetric(12.0, 5.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (dot, state) = if self.qemu.is_some() {
                        (egui::Color32::from_rgb(74, 222, 128), "Dev OS running")
                    } else if self.action_child.is_some() {
                        (egui::Color32::from_rgb(251, 191, 36), "working…")
                    } else {
                        (muted, "ready")
                    };
                    {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        // Breathing pulse while the Dev OS is running.
                        let t = ui.input(|i| i.time);
                        let r = if self.qemu.is_some() { 5.0 + 1.3 * (t * 3.0).sin() as f32 } else { 5.0 };
                        ui.painter().circle_filled(rect.center(), r, dot);
                    }
                    ui.label(state);
                    ui.separator();
                    ui.label(egui::RichText::new(format!("SDK {}", self.sdk_root.display())).color(muted));
                    if let Some(db) = &self.db {
                        let ok = db.checksum_ok;
                        ui.label(egui::RichText::new(if ok { "sdkcmds.dtbase OK" } else { "sdkcmds.dtbase CHECKSUM FAIL" })
                            .color(if ok { egui::Color32::from_rgb(74, 222, 128) } else { egui::Color32::from_rgb(248, 113, 113) }));
                    }
                    ui.separator();
                    ui.label(egui::RichText::new(format!("project {}", self.project_dir.display())).color(muted));
                });
            });

        // ── Left: searchable command registry ──────────────────────
        egui::SidePanel::left("commands").default_width(272.0).resizable(true).show(ctx, |ui| {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("SDK COMMANDS").size(13.0).strong().color(accent));
            ui.label(egui::RichText::new("from sdkcmds.dtbase").size(11.0).color(muted));
            ui.add_space(4.0);
            ui.text_edit_singleline(&mut self.cmd_filter).on_hover_text("Filter commands…");
            ui.add_space(4.0);
            ui.separator();
            let commands_h = (ui.available_height() * 0.42).max(120.0);
            egui::ScrollArea::vertical().id_salt("commands").max_height(commands_h).show(ui, |ui| {
                if let Some(db) = &self.db {
                    let needle = self.cmd_filter.to_lowercase();
                    let mut by_cat: BTreeMap<String, Vec<dtbase::CmdRecord>> = BTreeMap::new();
                    for r in &db.records {
                        if needle.is_empty()
                            || r.name.to_lowercase().contains(&needle)
                            || r.desc.to_lowercase().contains(&needle)
                        {
                            by_cat.entry(r.category.clone()).or_default().push(r.clone());
                        }
                    }
                    for (cat, recs) in by_cat {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(cat.to_uppercase()).size(11.0).strong().color(accent));
                            ui.label(egui::RichText::new(format!("{}", recs.len())).size(11.0).color(muted));
                        });
                        for r in recs {
                            let selected = self.selected_cmd.as_deref() == Some(&r.name);
                            let text = format!("{}  {}", r.name, r.desc);
                            if ui.selectable_label(selected, egui::RichText::new(text).size(12.5)).clicked() {
                                self.selected_cmd = Some(r.name.clone());
                                self.log(format!("{} [{}] -> {}\n  {}", r.name, r.category, r.target, r.usage));
                                match r.name.as_str() {
                                    "doctor" => { self.run_aegis(&["doctor"], "doctor"); }
                                    "info" => { self.run_aegis(&["info"], "info"); }
                                    "list" => { self.run_aegis(&["list"], "list"); }
                                    "cmd" => { self.run_aegis(&["cmd", "verify"], "cmd verify"); }
                                    _ => self.log(format!("usage: {} (use the action buttons for build/compile/run)", r.usage)),
                                }
                            }
                        }
                    }
                } else {
                    ui.label("sdkcmds.dtbase not loaded");
                }
            });
            // ── Blank terminal, sdkcmds.dtbase attached ──────────────
            ui.separator();
            ui.add_space(4.0);
            ui.label(egui::RichText::new("TERMINAL").size(13.0).strong().color(accent));
            if self.term_attached {
                if let Some(db) = &self.db {
                    ui.label(egui::RichText::new(format!(
                        "sdkcmds.dtbase attached · {} commands · checksum {}",
                        db.records.len(),
                        if db.checksum_ok { "OK" } else { "MISMATCH" }
                    )).size(11.0).color(egui::Color32::from_rgb(74, 222, 128)));
                } else {
                    ui.label(egui::RichText::new("sdkcmds.dtbase attached").size(11.0).color(egui::Color32::from_rgb(74, 222, 128)));
                }
            } else {
                ui.label(egui::RichText::new("sdkcmds.dtbase detached").size(11.0).color(egui::Color32::from_rgb(248, 113, 113)));
            }
            ui.horizontal(|ui| {
                if ui.small_button("Attach / Reload").clicked() {
                    self.reload_dtbase();
                }
                if self.term_attached && ui.small_button("Detach").clicked() {
                    self.term_attached = false;
                    self.term_print("sdkcmds.dtbase detached".into());
                }
                if ui.small_button("Clear").clicked() {
                    self.term_lines.clear();
                }
            });
            egui::Frame::default()
                .fill(egui::Color32::from_rgb(13, 10, 22))
                .inner_margin(egui::Margin::same(8.0))
                .show(ui, |ui| {
                    let term_h = (ui.available_height() * 0.30).max(70.0);
                    egui::ScrollArea::vertical().id_salt("term").max_height(term_h).stick_to_bottom(true).show(ui, |ui| {
                        for line in &self.term_lines {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace().size(12.0)).selectable(true));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("aegis>").monospace().color(accent));
                        // Tab completion + history when previously focused.
                        if self.term_focused && ui.input(|i| i.key_pressed(egui::Key::Tab)) {
                            self.term_complete();
                        }
                        if self.term_focused && ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                            if !self.term_history.is_empty() {
                                let idx = self.term_hist_idx.map(|i| i.saturating_sub(1)).unwrap_or(self.term_history.len() - 1);
                                self.term_hist_idx = Some(idx);
                                self.term_input = self.term_history[idx].clone();
                            }
                        }
                        if self.term_focused && ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                            if let Some(idx) = self.term_hist_idx {
                                if idx + 1 < self.term_history.len() {
                                    self.term_hist_idx = Some(idx + 1);
                                    self.term_input = self.term_history[idx + 1].clone();
                                } else {
                                    self.term_hist_idx = None;
                                    self.term_input.clear();
                                }
                            }
                        }
                        let resp = ui.text_edit_singleline(&mut self.term_input).on_hover_text("Tab completes from sdkcmds.dtbase · ↑/↓ history · Enter runs");
                        self.term_focused = resp.has_focus();
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            let line = self.term_input.clone();
                            self.term_input.clear();
                            self.run_terminal_line(&line);
                        }
                    });
                });
            ui.label(egui::RichText::new("blank terminal · registry-backed help/list/search/which · Tab completes").size(11.0).color(muted));
        });

        // ── Right: project + actions ───────────────────────────────
        egui::SidePanel::right("project").default_width(292.0).resizable(true).show(ctx, |ui| {
            egui::ScrollArea::vertical().id_salt("right-panel").show(ui, |ui| {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("PROJECT").size(13.0).strong().color(accent));
            ui.horizontal(|ui| {
                let mut proj = self.project_dir.display().to_string();
                let resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut proj)
                            .desired_width((ui.available_width() * 0.52).max(90.0))
                            .hint_text("Project folder"),
                    )
                    .on_hover_text("Type a folder path, Enter/Open applies it — or Browse… for the native dialog");
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Browse…").on_hover_text("Native folder dialog (KDE portal/kdialog/zenity, else built-in browser) · Ctrl+O").clicked() {
                    self.open_folder_dialog();
                }
                if ui.button("Open").clicked() || enter {
                    let p = PathBuf::from(proj.trim());
                    if p.is_dir() {
                        self.set_project_dir(p);
                    } else {
                        self.log(format!("not a folder: {} (tree unchanged)", p.display()));
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.small_button("Home").clicked() {
                    let p = dialog::home_dir();
                    self.set_project_dir(p);
                }
                if ui.small_button("Documents").clicked() {
                    let p = dialog::user_dir("DOCUMENTS");
                    self.set_project_dir(p);
                }
                if ui.small_button("Downloads").clicked() {
                    let p = dialog::user_dir("DOWNLOAD");
                    self.set_project_dir(p);
                }
                if ui.small_button("SDK").clicked() {
                    let p = self.sdk_root.clone();
                    self.set_project_dir(p);
                }
            });
            ui.add_space(4.0);
            let tree_h = (ui.available_height() * 0.30).max(90.0);
            egui::ScrollArea::vertical().id_salt("project-tree").max_height(tree_h).show(ui, |ui| {
                let tree = self.tree.clone();
                for (path, depth, is_dir) in tree {
                    // Skip descendants of collapsed directories.
                    if path.ancestors().any(|a| a != path && self.collapsed_dirs.contains(a)) {
                        continue;
                    }
                    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let indent = "    ".repeat(depth);
                    if is_dir {
                        let collapsed = self.collapsed_dirs.contains(&path);
                        let mark = if collapsed { "[+]" } else { "[-]" };
                        if ui
                            .selectable_label(false, egui::RichText::new(format!("{indent}{mark} 📁 {name}")).color(muted))
                            .on_hover_text("Click to collapse/expand")
                            .clicked()
                        {
                            if collapsed {
                                self.collapsed_dirs.remove(&path);
                            } else {
                                self.collapsed_dirs.insert(path.clone());
                            }
                        }
                    } else if ui.selectable_label(false, egui::RichText::new(format!("{indent}  {name}")).size(12.5)).clicked() {
                        self.open_file(&path);
                    }
                }
            });
            ui.separator();
            ui.add_space(4.0);
            ui.label(egui::RichText::new("ACTIONS").size(13.0).strong().color(accent));
            ui.add_space(4.0);
            let proj = self.project_dir.display().to_string();
            let full = |ui: &mut egui::Ui, label: &str| ui.add_sized([ui.available_width(), 30.0], egui::Button::new(label));
            if full(ui, "Check manifest").clicked() {
                let p = proj.clone();
                self.run_aegis(&["check", &p], "check");
            }
            if full(ui, "Build app").clicked() {
                let p = proj.clone();
                self.run_aegis(&["build", "--app", &p], "build");
            }
            if ui.add_sized([ui.available_width(), 34.0], egui::Button::new("Compile to Dev OS image").fill(accent)).clicked() {
                let p = proj.clone();
                let args: Vec<&str> = if self.compile_embed {
                    vec!["compile", "--app", &p, "--embed"]
                } else {
                    vec!["compile", "--app", &p]
                };
                self.run_aegis(&args, "compile");
            }
            ui.checkbox(&mut self.compile_embed, "also pre-install this app (--embed; terminal always is)");
            if full(ui, "Test").clicked() {
                let p = proj.clone();
                self.run_aegis(&["test", "--app", &p], "test");
            }
            ui.add_space(6.0);
            ui.label(egui::RichText::new("INSPECTOR — bundle / module").size(13.0).strong().color(accent));
            ui.text_edit_singleline(&mut self.insp_path).on_hover_text("Path to .apapplication or .apdrv");
            ui.horizontal(|ui| {
                if ui.button("Browse…").on_hover_text("Native file dialog for a .apapplication/.apdrv").clicked() {
                    self.open_file_dialog();
                }
                if ui.button("Inspect (summary)").clicked() {
                    let p = self.insp_path.clone();
                    if !p.is_empty() && self.run_aegis(&["inspect", "--json", &p], "inspect") {
                        self.insp_lines.clear();
                        self.insp_collect = true;
                    }
                }
                if ui.button("Hexdump 512").clicked() {
                    let p = self.insp_path.clone();
                    if !p.is_empty() && self.run_aegis(&["inspect", "--hexdump", "512", &p], "hexdump") {
                        self.insp_lines.clear();
                        self.insp_collect = true;
                    }
                }
            });
            if !self.insp_lines.is_empty() {
                let insp_h = (ui.available_height() * 0.22).max(70.0);
                egui::ScrollArea::vertical().id_salt("inspector").max_height(insp_h).show(ui, |ui| {
                    for line in &self.insp_lines {
                        ui.add(egui::Label::new(egui::RichText::new(line).monospace().size(11.0)).selectable(true));
                    }
                });
            }
            ui.separator();
            ui.add_space(6.0);
            ui.label(egui::RichText::new("NEW APP").size(13.0).strong().color(accent));
            ui.text_edit_singleline(&mut self.newapp_name).on_hover_text("Project name (kebab-case)");
            egui::ComboBox::from_label("template")
                .selected_text(self.newapp_template.clone())
                .show_ui(ui, |ui| {
                    for tpl in ["ui", "minimal", "console", "network", "zyrix"] {
                        ui.selectable_value(&mut self.newapp_template, tpl.to_string(), tpl);
                    }
                });
            if full(ui, "Create app from template").clicked() {
                let name = self.newapp_name.trim().to_string();
                if !name.is_empty() {
                    // New apps belong beside the other apps when we found
                    // the apps checkout; else beside the current project.
                    let parent = self
                        .apps_dir
                        .clone()
                        .or_else(|| self.project_dir.parent().map(|p| p.to_path_buf()))
                        .unwrap_or_else(|| self.sdk_root.clone());
                    let dest = parent.join(&name);
                    let dest_s = dest.display().to_string();
                    let tpl = self.newapp_template.clone();
                    if self.run_aegis(&["new", "app", &name, "--template", &tpl, "--dest", &dest_s], "new app") {
                        self.pending_new = Some(dest.clone());
                    }
                }
            }
            ui.separator();
            ui.add_space(6.0);
            ui.label(egui::RichText::new("DEBUGGER — serial watchpoints").size(13.0).strong().color(accent));
            ui.label(egui::RichText::new("host-side log triggers; guest has no debug stub yet").size(11.0).color(muted));
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.watch_input);
                if ui.button("Add").clicked() && !self.watch_input.is_empty() {
                    self.watch_patterns.push(self.watch_input.clone());
                    self.watch_input.clear();
                }
            });
            let mut remove_watch: Option<usize> = None;
            for (i, w) in self.watch_patterns.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!(">> {w}")).monospace().color(egui::Color32::from_rgb(74, 222, 128)));
                    if ui.small_button("x").clicked() {
                        remove_watch = Some(i);
                    }
                });
            }
            if let Some(i) = remove_watch {
                self.watch_patterns.remove(i);
            }
            ui.separator();
            ui.add_space(6.0);
            ui.label(egui::RichText::new("AI ASSISTANT").size(13.0).strong().color(accent));
            ui.label(egui::RichText::new("OpenCode / MCP / HTTP — your config, your session").size(11.0).color(muted));
            egui::ComboBox::from_label("backend")
                .selected_text(self.ai_mode.label())
                .show_ui(ui, |ui| {
                    for mode in assistant::AiMode::all() {
                        ui.selectable_value(&mut self.ai_mode, mode, mode.label());
                    }
                });
            match self.ai_mode {
                assistant::AiMode::OpenCode => {
                    // Guided pairing steps (live state, no dead buttons).
                    // Cached per command string: the old code stat'ed every
                    // PATH entry on every frame. split_paths is OS-aware
                    // (the old ':' split broke on Windows).
                    let detected = match self.ai_detected_cache.clone() {
                        Some((cmd, ok)) if cmd == self.ai_cmd => ok,
                        _ => {
                            let ok = std::path::Path::new(&self.ai_cmd).exists()
                                || dialog::has_program(&self.ai_cmd);
                            self.ai_detected_cache = Some((self.ai_cmd.clone(), ok));
                            ok
                        }
                    };
                    let step = |ok: Option<bool>, label: String, ui: &mut egui::Ui| {
                        let (mark, color) = match ok {
                            Some(true) => ("[OK]", egui::Color32::from_rgb(74, 222, 128)),
                            Some(false) => ("[!!]", egui::Color32::from_rgb(248, 113, 113)),
                            None => ("[--]", muted),
                        };
                        ui.label(egui::RichText::new(format!("{mark} {label}")).color(color).size(12.0));
                    };
                    step(Some(detected && !self.pair_version.is_empty()), format!("1. Binary found{}", if self.pair_version.is_empty() { String::new() } else { format!(" ({})", self.pair_version) }), ui);
                    step(self.pair_auth, "2. Authenticated (auth list shows a stored provider)".to_string(), ui);
                    step(if self.ai_model.trim().is_empty() { None } else { Some(true) }, "3. Model chosen (empty = OpenCode default, fine)".to_string(), ui);
                    step(self.pair_tested, "4. Test prompt answered STUDIO_OK".to_string(), ui);
                    if self.pair_tested == Some(true) {
                        ui.label(egui::RichText::new("Paired — ready to code. Ask below.").strong().color(egui::Color32::from_rgb(74, 222, 128)));
                    } else {
                        ui.label(egui::RichText::new("Not paired yet — complete steps 1-4.").color(egui::Color32::from_rgb(251, 191, 36)));
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("Check version").clicked() { self.pair_check_version(); }
                        if ui.small_button("Check auth").clicked() { self.pair_check_auth(); }
                        if ui.small_button("Send test prompt").clicked() { self.pair_send_test(); }
                    });
                    ui.text_edit_singleline(&mut self.ai_cmd).on_hover_text("OpenCode binary (or set STUDIO_OPENCODE_BIN)");
                    ui.text_edit_singleline(&mut self.ai_model).on_hover_text("Optional --model provider/model (empty = OpenCode default)");
                    ui.checkbox(&mut self.ai_auto, "auto-approve permissions (--auto)");
                    ui.label(egui::RichText::new(if detected { "opencode: found" } else { "opencode: NOT FOUND (install OpenCode)" })
                        .size(11.0)
                        .color(if detected { egui::Color32::from_rgb(74, 222, 128) } else { egui::Color32::from_rgb(248, 113, 113) }));
                }
                assistant::AiMode::Mcp => {
                    ui.text_edit_singleline(&mut self.ai_cmd).on_hover_text("MCP server command line (stdio), e.g. opencode mcp serve-or-your-server");
                    ui.horizontal(|ui| {
                        ui.label("tool");
                        ui.text_edit_singleline(&mut self.ai_tool);
                    });
                    if self.mcp_tx.is_none() {
                        if ui.button("Connect MCP").clicked() {
                            self.ai_connect_mcp();
                        }
                    } else {
                        if ui.button("Disconnect MCP").clicked() {
                            self.mcp_tx = None;
                            if let Some(mut child) = self.mcp_child.take() {
                                let _ = child.kill();
                            }
                            self.ai_system("MCP disconnected".into());
                        }
                    }
                }
                assistant::AiMode::Http => {
                    ui.text_edit_singleline(&mut self.ai_endpoint).on_hover_text("OpenAI-compatible base URL");
                    ui.text_edit_singleline(&mut self.ai_model).on_hover_text("Model (empty = gpt-4o-mini default in request)");
                    ui.label(egui::RichText::new("key from $OPENAI_API_KEY (never stored here)").size(11.0).color(muted));
                }
            }
            let ai_h = (ui.available_height() * 0.28).max(90.0);
            egui::ScrollArea::vertical().id_salt("ai-chat").max_height(ai_h).stick_to_bottom(true).show(ui, |ui| {
                for (role, text) in &self.ai_messages {
                    let (who, color) = if role == "You" {
                        ("You", accent)
                    } else if role == "assistant" {
                        ("AI", egui::Color32::from_rgb(74, 222, 128))
                    } else {
                        ("sys", muted)
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(who).strong().color(color));
                        ui.label(egui::RichText::new(text).size(12.0));
                    });
                }
                if self.ai_busy {
                    ui.label(egui::RichText::new("thinking…").color(muted));
                }
            });
            ui.horizontal(|ui| {
                let resp = ui.text_edit_singleline(&mut self.ai_input);
                let send = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add(egui::Button::new("Send").fill(accent)).clicked() || send {
                    self.ai_send();
                }
            });
            ui.add_space(6.0);
            if let Some(sel) = &self.selected_cmd {
                ui.label(egui::RichText::new(format!("selected: {sel}")).color(muted));
            }
            });
        });

        // ── Bottom: consoles ───────────────────────────────────────
        // User-resizable by drag (splitter), never content-driven:
        // the scroll areas inside are capped at the panel's *current*
        // inner height, so log volume cannot grow the panel (the old
        // "automatically tries fitting" bug). Dragging the splitter
        // is the only thing that changes this height.
        if self.show_consoles {
        egui::TopBottomPanel::bottom("consoles")
            .resizable(true)
            .default_height(240.0)
            .min_height(120.0)
            .max_height((ctx.input(|i| i.screen_rect.height()) * 0.6).max(240.0))
            .frame(egui::Frame::default().fill(egui::Color32::from_rgb(20, 16, 32)).inner_margin(egui::Margin::same(10.0)))
            .show(ctx, |ui| {
                ui.columns(2, |cols| {
                    cols[0].label(egui::RichText::new("OUTPUT — aegis actions").size(12.0).strong().color(accent));
                    egui::ScrollArea::vertical().id_salt("out").stick_to_bottom(true).max_height(cols[0].available_height().max(40.0)).show(&mut cols[0], |ui| {
                        for line in &self.output {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace().size(12.0)).selectable(true));
                        }
                    });
                    let dot = if self.qemu.is_some() { egui::Color32::from_rgb(74, 222, 128) } else { muted };
                    cols[1].horizontal(|ui| {
                        { let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover()); ui.painter().circle_filled(rect.center(), 5.0, dot); }
                        ui.label(egui::RichText::new("DEV OS SERIAL — live QEMU").size(12.0).strong().color(accent));
                        if ui.small_button("zyrix list").clicked() {
                            if let Some(q) = &self.qemu {
                                if let Some(tx) = &q.serial_tx {
                                    let _ = tx.send("zyrix list".to_string());
                                    self.serial_output.push_back("> zyrix list".into());
                                }
                            }
                        }
                        if ui.small_button("help").clicked() {
                            if let Some(q) = &self.qemu {
                                if let Some(tx) = &q.serial_tx {
                                    let _ = tx.send("help".to_string());
                                    self.serial_output.push_back("> help".into());
                                }
                            }
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("ser").stick_to_bottom(true).max_height((cols[1].available_height() - 32.0).max(40.0)).show(&mut cols[1], |ui| {
                        for line in &self.serial_output {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace().size(12.0)).selectable(true));
                        }
                    });
                    cols[1].horizontal(|ui| {
                        let resp = ui.text_edit_singleline(&mut self.serial_input).on_hover_text("Type into the dev OS: zyrix list / launch <id> / y");
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            let line = self.serial_input.clone();
                            self.serial_input.clear();
                            if let Some(q) = &self.qemu {
                                if let Some(tx) = &q.serial_tx {
                                    let _ = tx.send(line.clone());
                                    self.serial_output.push_back(format!("> {line}"));
                                }
                            } else {
                                self.log("QEMU not running — boot the Dev OS first".into());
                            }
                        }
                        ui.label(egui::RichText::new("Enter sends to dev OS").color(muted).size(11.0));
                    });
                });
            });
        }

        // ── Center: editor with tabs ───────────────────────────────
        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(egui::Color32::from_rgb(24, 19, 38)).inner_margin(egui::Margin::same(10.0)))
            .show(ctx, |ui| {
                // Tab bar
                ui.horizontal(|ui| {
                    if self.tabs.is_empty() {
                        ui.label(egui::RichText::new("Editor").strong().size(14.0));
                    }
                    let mut to_close: Option<usize> = None;
                    for (i, tab) in self.tabs.iter().enumerate() {
                        let name = tab.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let label = if tab.deleted {
                            format!("{name} (deleted)")
                        } else if tab.external_changed {
                            format!("{name} !")
                        } else if tab.dirty {
                            format!("{name} *")
                        } else {
                            name
                        };
                        if ui.selectable_label(i == self.active_tab, label).clicked() {
                            self.active_tab = i;
                            self.show_display = false;
                        }
                        if ui.small_button("x").on_hover_text("Close tab").clicked() {
                            // Dirty tabs ask first — the old code silently
                            // discarded unsaved edits on close.
                            if tab.dirty {
                                self.confirm_close = Some(i);
                            } else {
                                to_close = Some(i);
                            }
                        }
                    }
                    if let Some(i) = to_close {
                        self.close_tab(i);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.qemu_fb.is_some() {
                            let mut btn = egui::Button::new("🖥 Dev OS display");
                            if self.show_display {
                                btn = btn.fill(accent);
                            }
                            if ui.add(btn).on_hover_text("Embedded QEMU display (QMP screendump/input)").clicked() {
                                self.show_display = !self.show_display;
                            }
                        }
                        let dirty = self.tabs.get(self.active_tab).map(|t| t.dirty).unwrap_or(false);
                        let save_btn = egui::Button::new("Save");
                        let save_btn = if dirty { save_btn.fill(accent) } else { save_btn };
                        if ui.add(save_btn).clicked() {
                            self.save_file();
                        }
                    });
                });
                // External-change conflict banner (live agent edits)
                let conflict = self.tabs.get(self.active_tab).and_then(|tab| {
                    if tab.external_changed {
                        Some(("changed on disk — your unsaved edits are kept. Reload to take the agent version?", tab.path.clone()))
                    } else if tab.deleted {
                        Some(("file deleted on disk (agent removed it). Save recreates it, or close the tab.", tab.path.clone()))
                    } else {
                        None
                    }
                });
                if let Some((msg, path)) = conflict {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(msg).color(egui::Color32::from_rgb(251, 191, 36)));
                        if ui.button("Reload from disk").clicked() {
                            match std::fs::read_to_string(&path) {
                                Ok(text) => {
                                    if let Some(idx) = self.active_idx() {
                                        if let Some(tab) = self.tabs.get_mut(idx) {
                                            tab.text = text;
                                            tab.dirty = false;
                                            tab.external_changed = false;
                                            tab.deleted = false;
                                        }
                                    }
                                }
                                Err(e) => self.log(format!("reload {}: {e}", path.display())),
                            }
                        }
                        if ui.button("Keep mine").clicked() {
                            if let Some(idx) = self.active_idx() {
                                if let Some(tab) = self.tabs.get_mut(idx) {
                                    tab.external_changed = false;
                                }
                            }
                        }
                    });
                }
                // Find / replace bar (editor mode only)
                if !self.show_display { ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Find").color(muted));
                    ui.text_edit_singleline(&mut self.find_text);
                    ui.label(egui::RichText::new("Replace").color(muted));
                    ui.text_edit_singleline(&mut self.replace_text);
                    if ui.button("Count").clicked() {
                        if let Some(tab) = self.tabs.get(self.active_tab) {
                            if self.find_text.is_empty() {
                                self.find_status = "empty find text".into();
                            } else {
                                let n = tab.text.matches(&self.find_text).count();
                                self.find_status = format!("{n} matches");
                            }
                        }
                    }
                    if ui.button("Replace first").clicked() {
                        self.replace_first();
                    }
                    if ui.button("Replace all").clicked() {
                        self.replace_all();
                    }
                    if !self.find_status.is_empty() {
                        ui.label(egui::RichText::new(&self.find_status).color(muted));
                    }
                }); }
                ui.separator();
                if self.show_display && self.qemu_fb.is_some() {
                    self.display_view(ui);
                } else if self.tabs.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(120.0);
                        ui.label(egui::RichText::new("Purple Studio").size(34.0).strong().color(accent));
                        ui.label(egui::RichText::new("Open a source file from the Project panel").size(16.0).color(muted));
                        ui.label(egui::RichText::new("then Build, Compile to Dev OS image, and Boot Dev OS to run it live").color(muted));
                    });
                } else if let Some(active) = self.active_idx() {
                    // Edit the tab text in place (the old code cloned the
                    // whole file twice per frame). Row count follows the
                    // actual panel height instead of a fixed 28.
                    let rows = (ui.available_height() / (EDITOR_FONT_SIZE * 1.35)).clamp(5.0, 200.0) as usize;
                    egui::ScrollArea::vertical().id_salt("editor").show(ui, |ui| {
                        let tab = &mut self.tabs[active];
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut tab.text)
                                .font(egui::FontId::monospace(EDITOR_FONT_SIZE))
                                .desired_rows(rows)
                                .desired_width(f32::INFINITY)
                                .layouter(&mut |ui: &egui::Ui, text: &str, wrap_width: f32| {
                                    highlight_layout(ui, text, wrap_width)
                                }),
                        );
                        if resp.changed() {
                            tab.dirty = true;
                        }
                    });
                }
            });
        // Cinematic splash on top of everything (until done/skipped).
        self.splash_overlay(ctx);
    }

    fn replace_first(&mut self) {
        if self.find_text.is_empty() || self.tabs.is_empty() {
            return;
        }
        let idx = self.active_tab.min(self.tabs.len() - 1);
        let tab = &mut self.tabs[idx];
        if let Some(pos) = tab.text.find(&self.find_text) {
            let needle = self.find_text.clone();
            let repl = self.replace_text.clone();
            tab.text.replace_range(pos..pos + needle.len(), &repl);
            tab.dirty = true;
            self.find_status = "replaced first".into();
        } else {
            self.find_status = "not found".into();
        }
    }

    fn replace_all(&mut self) {
        if self.find_text.is_empty() || self.tabs.is_empty() {
            return;
        }
        let idx = self.active_tab.min(self.tabs.len() - 1);
        let tab = &mut self.tabs[idx];
        let n = tab.text.matches(&self.find_text).count();
        if n > 0 {
            tab.text = tab.text.replace(&self.find_text, &self.replace_text);
            tab.dirty = true;
        }
        self.find_status = format!("replaced {n}");
    }
}

/// Map an egui Key to a QMP qcode name (subset; None = ignore).
/// Shifted punctuation comes from the guest-side shift state: we
/// forward base keysyms plus explicit shift_l transitions.
fn qcode_for_key(key: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    Some(match key {
        A => "a", B => "b", C => "c", D => "d", E => "e", F => "f", G => "g", H => "h",
        I => "i", J => "j", K => "k", L => "l", M => "m", N => "n", O => "o", P => "p",
        Q => "q", R => "r", S => "s", T => "t", U => "u", V => "v", W => "w", X => "x",
        Y => "y", Z => "z",
        Num0 => "0", Num1 => "1", Num2 => "2", Num3 => "3", Num4 => "4",
        Num5 => "5", Num6 => "6", Num7 => "7", Num8 => "8", Num9 => "9",
        Enter => "ret", Space => "spc", Tab => "tab", Backspace => "backspace",
        Escape => "esc",
        ArrowUp => "up", ArrowDown => "down", ArrowLeft => "left", ArrowRight => "right",
        F1 => "f1", F2 => "f2", F3 => "f3", F4 => "f4", F5 => "f5", F6 => "f6",
        F7 => "f7", F8 => "f8", F9 => "f9", F10 => "f10", F11 => "f11", F12 => "f12",
        // Real egui 0.29 variant names (Equals/OpenBracket/CloseBracket).
        // NOTE: a misspelled variant here becomes a catch-all *binding*
        // pattern in Rust — Equal/BracketLeft previously shadowed every
        // arm below them. Keep names exact.
        Minus => "minus", Equals => "equal", Period => "dot", Comma => "comma",
        Slash => "slash", Backslash => "backslash", Semicolon => "semicolon",
        Quote => "apostrophe", OpenBracket => "bracket_left", CloseBracket => "bracket_right",
        Colon => "semicolon", Pipe => "backslash", Questionmark => "slash",
        Plus => "equal", Backtick => "grave_accent",
        Insert => "insert", Delete => "delete", Home => "home", End => "end",
        PageUp => "pgup", PageDown => "pgdn",
        _ => return None,
    })
}

/// Syntax highlighting + line-number gutter layouter for the editor.
/// Colors: keywords violet, strings amber, comments grey, numbers cyan,
/// default warm white. Line numbers are dimmed gutter text per line.
fn highlight_layout(ui: &egui::Ui, text: &str, wrap_width: f32) -> std::sync::Arc<egui::Galley> {
    use egui::text::{LayoutJob, TextFormat};
    let default_color = egui::Color32::from_rgb(232, 226, 245);
    let kw_color = egui::Color32::from_rgb(196, 160, 255);
    let str_color = egui::Color32::from_rgb(255, 196, 110);
    let com_color = egui::Color32::from_rgb(130, 120, 155);
    let num_color = egui::Color32::from_rgb(110, 210, 240);
    let gutter_color = egui::Color32::from_rgb(100, 92, 130);
    let font_id = egui::FontId::monospace(EDITOR_FONT_SIZE);
    let fmt = |color: egui::Color32| TextFormat {
        font_id: font_id.clone(),
        color,
        ..Default::default()
    };
    const KEYWORDS: &[&str] = &[
        "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "use", "mod", "const",
        "static", "if", "else", "match", "for", "while", "loop", "return", "break", "continue",
        "move", "ref", "unsafe", "extern", "crate", "self", "Self", "true", "false", "in", "as",
        "where", "dyn", "async", "await", "type", "super",
    ];
    let lines: Vec<&str> = text.lines().collect();
    let width = lines.len().to_string().len().max(1);
    let mut job = LayoutJob::default();
    for (idx, line) in lines.iter().enumerate() {
        job.append(&format!("{:>width$}  ", idx + 1, width = width), 0.0, fmt(gutter_color));
        // Per-line tokenizer over *chars*. The old byte-index version
        // sliced `line[i..i+1]` and cast bytes to char, which panics /
        // mangles on any non-ASCII (—, →, emoji) in the edited file.
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0usize;
        let mut word = String::new();
        let flush_word = |job: &mut LayoutJob, word: &mut String| {
            if word.is_empty() {
                return;
            }
            let color = if KEYWORDS.contains(&word.as_str()) {
                kw_color
            } else if word.chars().all(|c| c.is_ascii_digit() || c == '_') && word.chars().any(|c| c.is_ascii_digit()) {
                num_color
            } else {
                default_color
            };
            job.append(word.as_str(), 0.0, fmt(color));
            word.clear();
        };
        while i < chars.len() {
            let c = chars[i];
            // Comment check without allocating the rest of the line on
            // every char (that was O(n²) per line); collect only here.
            if (c == '/' && chars.get(i + 1) == Some(&'/')) || (c == '#' && i == 0) {
                flush_word(&mut job, &mut word);
                let rest: String = chars[i..].iter().collect();
                job.append(&rest, 0.0, fmt(com_color));
                break;
            } else if c == '"' {
                flush_word(&mut job, &mut word);
                let mut tok = String::from(c);
                i += 1;
                while i < chars.len() {
                    let sc = chars[i];
                    tok.push(sc);
                    i += 1;
                    if sc == '\\' {
                        if i < chars.len() {
                            tok.push(chars[i]);
                            i += 1;
                        }
                    } else if sc == '"' {
                        break;
                    }
                }
                job.append(&tok, 0.0, fmt(str_color));
            } else if c.is_alphanumeric() || c == '_' {
                word.push(c);
                i += 1;
            } else {
                flush_word(&mut job, &mut word);
                job.append(c.to_string().as_str(), 0.0, fmt(default_color));
                i += 1;
            }
        }
        flush_word(&mut job, &mut word);
        job.append("\n", 0.0, fmt(default_color));
    }
    job.wrap.max_width = wrap_width;
    ui.painter().layout_job(job)
}

impl eframe::App for StudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ui(ctx);
    }

    /// eframe calls this periodically and on shutdown: persist settings
    /// (window size is only in `settings`, the rest mirrors live fields).
    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.persist_settings();
    }
}

fn main() -> eframe::Result<()> {
    // CLI dialog probe (also useful from scripts):
    //   purple-studio --pick-folder [initial-dir]   -> prints chosen path
    //   purple-studio --pick-file [initial-path]    -> prints chosen path
    // Exit codes: 0 selected, 1 cancelled, 2 unavailable.
    {
        let args: Vec<String> = std::env::args().collect();
        let mode = args.iter().find(|a| *a == "--pick-folder" || *a == "--pick-file");
        if let Some(mode) = mode {
            let initial = args
                .iter()
                .skip_while(|a| *a != mode)
                .nth(1)
                .map(PathBuf::from)
                .unwrap_or_else(dialog::home_dir);
            let outcome = if mode == "--pick-folder" {
                dialog::pick_folder(&initial, "Open Project Folder")
            } else {
                dialog::pick_file(&initial, "Open Bundle / Module")
            };
            match outcome {
                dialog::PickOutcome::Selected(p) => {
                    println!("{}", p.display());
                    return Ok(());
                }
                dialog::PickOutcome::Cancelled => {
                    eprintln!("cancelled");
                    std::process::exit(1);
                }
                dialog::PickOutcome::Unavailable(e) => {
                    eprintln!("unavailable: {e}");
                    std::process::exit(2);
                }
            }
        }
    }
    // Headless screenshot mode (no display server required):
    // PURPLE_STUDIO_SCREENSHOT=/path/out.png purple-studio
    if let Ok(out) = std::env::var("PURPLE_STUDIO_SCREENSHOT") {
        let mut app = StudioApp::new();
        // Seed the attached terminal so the screenshot shows it in use.
        // Live-edit demo: temp project + external writer thread (screenshot proof).
        {
            let demo_dir = std::env::temp_dir().join("purple-studio-live-demo");
            let _ = std::fs::create_dir_all(demo_dir.join("src"));
            let demo_file = demo_dir.join("src/demo.rs");
            let _ = std::fs::write(&demo_file, "fn main() {\n    // live reload demo\n    let value = 1;\n}\n");
            app.project_dir = demo_dir.clone();
            app.refresh_tree();
            app.start_watcher();
            app.open_file(&demo_file);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(400));
                let _ = std::fs::write(
                    &demo_file,
                    "fn main() {\n    // live reload demo\n    let value = 1;\n    // EDITED EXTERNALLY by agent at runtime\n    let live = true;\n}\n",
                );
            });
        }
        // Seed inspector with a real bundle summary (synchronous aegis inspect).
        // Dynamic ancestor search (the old fixed relative path never
        // existed after the SDK relocation).
        let seed_bundle = find_seed_bundle(&app.sdk_root);
        if seed_bundle.exists() {
            if let Ok(out) = std::process::Command::new(&app.aegis)
                .env("AEGIS_SDK_ROOT", &app.sdk_root)
                .args(["inspect", "--json"])
                .arg(&seed_bundle)
                .output()
            {
                let text = String::from_utf8_lossy(&out.stdout).to_string();
                app.insp_path = seed_bundle.display().to_string();
                app.insp_lines = text.lines().map(|l| l.to_string()).collect();
            }
        }
        app.watch_patterns.push("Application started".to_string());
        // Screenshot proof for the built-in browser: PURPLE_STUDIO_BROWSER_DEMO=1
        if std::env::var("PURPLE_STUDIO_BROWSER_DEMO").is_ok() {
            app.browser = Some(dialog::BrowserState::new(app.sdk_root.clone(), dialog::BrowserMode::Folder));
        }
        if std::env::var("PURPLE_STUDIO_SETTINGS_DEMO").is_ok() {
            app.show_settings = true;
        }
        if std::env::var("PURPLE_STUDIO_DISPLAY_DEMO").is_ok() {
            // Synthetic framebuffer so the embedded-display tab can be
            // screenshot-verified without booting QEMU.
            let (w, h) = (1280u32, 800u32);
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    pixels[i] = (x * 255 / w) as u8;
                    pixels[i + 1] = (y * 255 / h) as u8;
                    pixels[i + 2] = 180;
                    pixels[i + 3] = 255;
                }
            }
            // White title-bar-ish block + watermark-ish corner pill.
            for y in 0..40 {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    pixels[i] = 245;
                    pixels[i + 1] = 240;
                    pixels[i + 2] = 255;
                }
            }
            app.qemu_fb = Some(Arc::new(Mutex::new(runner::Framebuffer {
                width: w,
                height: h,
                pixels,
                version: 1,
                visible: true,
            })));
            app.show_display = true;
        }
        app.run_terminal_line("help compile");
        app.run_terminal_line("which compile");
        app.run_terminal_line("search package");
        match screenshot::capture(&mut app, &out, 4) {
            Ok(()) => {
                println!("screenshot written: {out}");
                return Ok(());
            }
            Err(e) => {
                eprintln!("screenshot failed: {e}");
                std::process::exit(1);
            }
        }
    }
    // Window geometry from persisted settings (Window panel / config
    // file), not a hardcoded 1500×950. Env overrides for one-off runs:
    // PURPLE_STUDIO_WIDTH / PURPLE_STUDIO_HEIGHT.
    let pre = config::Settings::load();
    let width = std::env::var("PURPLE_STUDIO_WIDTH")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(pre.window_width)
        .max(config::MIN_WINDOW_WIDTH);
    let height = std::env::var("PURPLE_STUDIO_HEIGHT")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(pre.window_height)
        .max(config::MIN_WINDOW_HEIGHT);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([width, height])
            .with_min_inner_size([config::MIN_WINDOW_WIDTH, config::MIN_WINDOW_HEIGHT])
            .with_resizable(true),
        ..Default::default()
    };
    eframe::run_native(
        "Purple Studio — Aegis64/PurpleOS SDK",
        options,
        Box::new(|_cc| Ok(Box::new(StudioApp::new()))),
    )
}

#[cfg(test)]
mod terminal_tests {
    use super::*;

    fn app() -> StudioApp {
        StudioApp::new()
    }

    #[test]
    fn help_compile_shows_registry_usage() {
        let mut a = app();
        assert!(a.term_attached, "terminal must start attached(raw db at SDK root)");
        a.run_terminal_line("help compile");
        assert!(a.term_lines.iter().any(|l| l.contains("aegis compile")), "lines: {:?}", a.term_lines);
    }

    #[test]
    fn which_and_search_use_registry() {
        let mut a = app();
        a.run_terminal_line("which compile");
        assert!(a.term_lines.iter().any(|l| l.contains("aegis:compile")), "{:?}", a.term_lines);
        a.term_lines.clear();
        a.run_terminal_line("search package");
        assert!(a.term_lines.iter().any(|l| l.contains("package")), "{:?}", a.term_lines);
    }

    #[test]
    fn list_groups_by_category() {
        let mut a = app();
        a.run_terminal_line("list");
        assert!(a.term_lines.iter().any(|l| l == "[AppDev]"), "{:?}", a.term_lines.iter().take(6).collect::<Vec<_>>());
    }

    #[test]
    fn detach_then_attach_restores_registry() {
        let mut a = app();
        a.run_terminal_line("detach");
        assert!(!a.term_attached);
        a.term_lines.clear();
        a.run_terminal_line("help compile");
        assert!(a.term_lines.iter().any(|l| l.contains("detached")), "{:?}", a.term_lines);
        a.run_terminal_line("attach");
        assert!(a.term_attached);
    }

    #[test]
    fn qcode_mapping_covers_punctuation() {
        assert_eq!(qcode_for_key(egui::Key::A), Some("a"));
        assert_eq!(qcode_for_key(egui::Key::Period), Some("dot"));
        assert_eq!(qcode_for_key(egui::Key::Equals), Some("equal"));
        assert_eq!(qcode_for_key(egui::Key::OpenBracket), Some("bracket_left"));
        assert_eq!(qcode_for_key(egui::Key::Enter), Some("ret"));
        assert_eq!(qcode_for_key(egui::Key::Copy), None);
    }

    #[test]
    fn tab_completion_uses_registry_names() {
        let mut a = app();
        a.term_input = "compil".to_string();
        a.term_complete();
        assert_eq!(a.term_input, "compile");
    }

    #[test]
    fn clear_empties_and_echo_is_recorded() {
        let mut a = app();
        a.run_terminal_line("which doctor");
        assert!(a.term_lines.iter().any(|l| l.starts_with("aegis> which doctor")));
        a.run_terminal_line("clear");
        assert!(a.term_lines.is_empty());
    }
}

/// Pairing predicates (pure, unit-tested): auth list succeeded and shows a
/// stored provider; test prompt answered with the exact marker.
pub(crate) fn pair_auth_ok(exit_ok: bool, lines: &[String]) -> bool {
    exit_ok && lines.iter().any(|l| l.contains("stored"))
}

pub(crate) fn pair_test_ok(exit_ok: bool, joined_output: &str) -> bool {
    exit_ok && joined_output.contains("STUDIO_OK")
}

#[cfg(test)]
mod pairing_tests {
    use super::{pair_auth_ok, pair_test_ok};

    #[test]
    fn auth_predicate() {
        assert!(pair_auth_ok(true, &["Google  Google  stored".into()]));
        assert!(!pair_auth_ok(true, &["no credentials".into()]));
        assert!(!pair_auth_ok(false, &["stored".into()]));
    }

    #[test]
    fn test_predicate() {
        assert!(pair_test_ok(true, "blah\nSTUDIO_OK\n"));
        assert!(!pair_test_ok(true, "something else"));
        assert!(!pair_test_ok(false, "STUDIO_OK"));
    }
}
