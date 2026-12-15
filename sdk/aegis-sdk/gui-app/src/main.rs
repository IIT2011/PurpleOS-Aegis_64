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
mod dtbase;
mod screenshot;
mod runner;

use runner::{find_aegis, UiEvent};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender};

fn find_sdk_root() -> PathBuf {
    if let Ok(p) = std::env::var("AEGIS_SDK_ROOT") {
        return PathBuf::from(p);
    }
    let mut dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf()));
    while let Some(d) = dir {
        if d.join("sdkcmds.dtbase").exists() {
            return d;
        }
        if d.join("SDK/sdkcmds.dtbase").exists() {
            return d.join("SDK");
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    PathBuf::from(".") // no hardcoded fallback; dtbase load fails gracefully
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
    tree: Vec<(PathBuf, usize, bool)>,
    output: Vec<String>,
    serial_output: Vec<String>,
    serial_input: String,
    display: String,
    memory: String,
    status: String,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    action_child: Option<Child>,
    qemu: Option<runner::QemuSession>,
    selected_cmd: Option<String>,
    cmd_filter: String,
    themed: bool,
    // Terminal (blank, sdkcmds.dtbase-attached) state
    term_lines: Vec<String>,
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
        let db_path = sdk_root.join("sdkcmds.dtbase");
        let db = dtbase::load(&db_path).ok();
        let (tx, rx) = runner::make_channel();
        let (term_tx, term_rx) = runner::make_channel();
        let aegis = find_aegis(&sdk_root);
        let mut app = Self {
            sdk_root,
            db,
            aegis,
            project_dir: PathBuf::new(),
            tree: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            output: Vec::new(),
            serial_output: Vec::new(),
            serial_input: String::new(),
            display: "gtk".to_string(),
            memory: "256M".to_string(),
            status: "ready".to_string(),
            tx,
            rx,
            action_child: None,
            qemu: None,
            selected_cmd: None,
            cmd_filter: String::new(),
            themed: false,
            term_lines: Vec::new(),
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
            watcher_stop: None,
            ai_messages: Vec::new(),
            ai_input: String::new(),
            ai_mode: assistant::AiMode::OpenCode,
            ai_cmd: std::env::var("STUDIO_OPENCODE_BIN").unwrap_or_else(|_| "opencode".to_string()),
            ai_model: String::new(),
            ai_auto: false,
            ai_endpoint: "https://api.openai.com/v1".to_string(),
            ai_tool: "chat".to_string(),
            ai_pending: Vec::new(),
            ai_collect: false,
            ai_busy: false,
            ai_next_id: 10,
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
        // Default project: the integrated Purple Files app if present.
        let home = app.sdk_root.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let candidate = home.join("Aegis_Purple-Applications/applications/purple-files");
        app.project_dir = if candidate.exists() { candidate } else { app.sdk_root.clone() };
        app.refresh_tree();
        app.start_watcher();
        app.pair_check_version();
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
        self.output.push(line);
        if self.output.len() > 2000 {
            self.output.remove(0);
        }
    }

    fn refresh_tree(&mut self) {
        self.tree.clear();
        fn walk(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, usize, bool)>) {
            if depth > 4 {
                return;
            }
            let Ok(read) = std::fs::read_dir(dir) else { return };
            let mut entries: Vec<_> = read.flatten().collect();
            entries.sort_by_key(|e| {
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                (!is_dir, e.file_name())
            });
            for entry in entries {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name == "target" || name == ".git" || name == "out" {
                    continue;
                }
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                out.push((path.clone(), depth, is_dir));
                if is_dir {
                    walk(&path, depth + 1, out);
                }
            }
        }
        let root = self.project_dir.clone();
        walk(&root, 0, &mut self.tree);
    }

    fn term_print(&mut self, line: String) {
        self.term_lines.push(line);
        if self.term_lines.len() > 2000 {
            self.term_lines.remove(0);
        }
    }

    fn reload_dtbase(&mut self) {
        let path = self.sdk_root.join("sdkcmds.dtbase");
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
        let mut tokens: Vec<String> = line
            .split_whitespace()
            .map(|s| s.trim_matches('"').trim_matches('\'').to_string())
            .collect();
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
        self.ai_messages.push(("system".to_string(), text));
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
        self.ai_input.clear();
        self.ai_messages.push(("You".to_string(), text.clone()));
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
                let _ = tx.send(assistant::tools_call_request(&self.ai_tool, &text, id));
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
                let body_path = std::env::temp_dir().join(format!("purple-ai-{}.json", std::process::id()));
                if std::fs::write(&body_path, &body).is_err() {
                    self.ai_system("failed to write request temp file".into());
                    return;
                }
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
        if idx < self.tabs.len() {
            self.tabs.remove(idx);
        }
        if self.active_tab >= self.tabs.len() && !self.tabs.is_empty() {
            self.active_tab = self.tabs.len() - 1;
        }
    }

    fn save_file(&mut self) {
        if self.tabs.is_empty() {
            self.log("no file open to save".into());
            return;
        }
        let (path, text) = {
            let tab = &self.tabs[self.active_tab];
            (tab.path.clone(), tab.text.clone())
        };
        match std::fs::write(&path, &text) {
            Ok(()) => {
                self.tabs[self.active_tab].dirty = false;
                self.tabs[self.active_tab].deleted = false;
                self.tabs[self.active_tab].external_changed = false;
                self.status = format!("saved {}", path.display());
                self.log(format!("saved {}", path.display()));
            }
            Err(e) => self.log(format!("save {}: {e}", path.display())),
        }
    }

    fn run_aegis(&mut self, args: &[&str], label: &str) {
        if self.action_child.is_some() {
            self.log("busy: an action is already running".into());
            return;
        }
        self.log(format!("$ aegis {}", args.join(" ")));
        self.status = format!("running: {label}");
        let mut cmd = Command::new(&self.aegis);
        cmd.args(args).env("AEGIS_SDK_ROOT", &self.sdk_root);
        match runner::spawn_streaming(cmd, self.tx.clone()) {
            Some(child) => self.action_child = Some(child),
            None => self.log(format!("failed to spawn {}", self.aegis.display())),
        }
    }

    fn boot_devos(&mut self) {
        if self.qemu.is_some() {
            self.log("dev OS already running".into());
            return;
        }
        let image = self.sdk_root.join("devos/build/dev-uefi.img");
        if !image.exists() {
            self.log(format!("dev image missing: {} — run `aegis compile` first (Compile button below builds it)", image.display()));
            return;
        }
        self.log(format!("booting Dev OS in QEMU (display={}, memory={}) …", self.display, self.memory));
        self.log("in Serial pane: type `zyrix list`, `launch <id>`, then `y` at the prompt".into());
        match runner::boot_devos(&image, &self.display, &self.memory, self.tx.clone()) {
            Ok(session) => {
                self.log(format!("QEMU serial on 127.0.0.1:{}", session.serial_port));
                self.status = "Dev OS running in QEMU".into();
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
                    self.ai_messages.push(("assistant".to_string(), text));
                    self.ai_busy = false;
                }
                UiEvent::SerialLine(l) => {
                    let watched = self.watch_patterns.iter().any(|w| !w.is_empty() && l.contains(w.as_str()));
                    let shown = if watched { format!(">>WATCH {l}") } else { l };
                    self.serial_output.push(shown);
                    if self.serial_output.len() > 2000 {
                        self.serial_output.remove(0);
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
        if let Some(child) = self.action_child.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                self.action_child = None;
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
                    self.ai_messages.push(("assistant".to_string(), if reply.is_empty() { "(no output)".to_string() } else { reply }));
                    self.ai_pending.clear();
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
                            for l in &self.pair_lines {
                                self.ai_messages.push(("system".to_string(), l.clone()));
                            }
                        }
                        "test" => {
                            let joined = self.pair_lines.join("\n");
                            self.pair_tested = Some(pair_test_ok(status.success(), &joined));
                            self.ai_messages.push(("system".to_string(), format!("pair test prompt -> {}", if self.pair_tested == Some(true) { "OK (STUDIO_OK received)" } else { "FAILED (see Output pane / opencode run manually)" })));
                        }
                        _ => {}
                    }
                    self.pair_lines.clear();
                }
                if let Some(dest) = self.pending_new.take() {
                    self.project_dir = dest;
                    self.refresh_tree();
                    self.start_watcher();
                    self.log("new project opened".into());
                }
            }
        }
        if let Some(q) = self.qemu.as_mut() {
            if let Ok(Some(status)) = q.child.try_wait() {
                self.qemu = None;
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
        let accent = egui::Color32::from_rgb(139, 92, 246); // PurpleOS violet
        let accent_dim = egui::Color32::from_rgb(109, 72, 201);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(22, 18, 34);
        visuals.window_fill = egui::Color32::from_rgb(28, 23, 43);
        visuals.faint_bg_color = egui::Color32::from_rgb(34, 28, 51);
        visuals.extreme_bg_color = egui::Color32::from_rgb(16, 13, 26);
        visuals.hyperlink_color = accent;
        visuals.selection.bg_fill = egui::Color32::from_rgba_unmultiplied(139, 92, 246, 110);
        visuals.selection.stroke = egui::Stroke::new(1.0_f32, accent);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(43, 36, 64);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(36, 30, 54);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(56, 47, 82);
        visuals.widgets.active.bg_fill = accent_dim;
        visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(58, 48, 84));
        for w in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
            w.rounding = egui::Rounding::same(6.0);
            w.expansion = 2.0;
        }
        visuals.window_rounding = egui::Rounding::same(10.0);
        visuals.menu_rounding = egui::Rounding::same(6.0);
        ctx.set_visuals(visuals);
        let mut spacing = (*ctx.style()).spacing.clone();
        spacing.item_spacing = egui::vec2(8.0, 6.0);
        spacing.button_padding = egui::vec2(10.0, 5.0);
        spacing.window_margin = egui::Margin::same(10.0);
        let mut style = (*ctx.style()).clone();
        style.spacing = spacing;
        ctx.set_style(style);
    }

    pub(crate) fn ui(&mut self, ctx: &egui::Context) {
        self.apply_theme(ctx);
        self.drain_events();
        if self.action_child.is_some() || self.term_child.is_some() || self.qemu.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let accent = egui::Color32::from_rgb(139, 92, 246);
        let muted = egui::Color32::from_rgb(165, 155, 190);

        // ── Top bar ────────────────────────────────────────────────
        egui::TopBottomPanel::top("top")
            .frame(egui::Frame::default().fill(egui::Color32::from_rgb(30, 24, 48)).inner_margin(egui::Margin::symmetric(12.0, 8.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Purple Studio").size(20.0).strong().color(accent));
                    ui.label(egui::RichText::new("Aegis64 / PurpleOS SDK").color(muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.text_edit_singleline(&mut self.memory).on_hover_text("QEMU -m value");
                        ui.label("mem");
                        ui.text_edit_singleline(&mut self.display).on_hover_text("QEMU -display value (gtk|sdl|none|vnc=:0)");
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
                    { let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover()); ui.painter().circle_filled(rect.center(), 5.0, dot); }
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
            egui::ScrollArea::vertical().id_salt("commands").max_height(360.0).show(ui, |ui| {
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
                                    "doctor" => self.run_aegis(&["doctor"], "doctor"),
                                    "info" => self.run_aegis(&["info"], "info"),
                                    "list" => self.run_aegis(&["list"], "list"),
                                    "cmd" => self.run_aegis(&["cmd", "verify"], "cmd verify"),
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
                    egui::ScrollArea::vertical().id_salt("term").max_height(150.0).show(ui, |ui| {
                        for line in &self.term_lines {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace().size(12.0)).selectable(true));
                        }
                        ui.allocate_space(egui::vec2(ui.available_width(), 120.0));
                        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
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
                if ui.text_edit_singleline(&mut proj).changed() {
                    self.project_dir = PathBuf::from(proj);
                }
                if ui.button("Open").clicked() {
                    self.refresh_tree();
                    self.start_watcher();
                }
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt("project-tree").max_height(170.0).show(ui, |ui| {
                let tree = self.tree.clone();
                for (path, depth, is_dir) in tree {
                    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let indent = "    ".repeat(depth);
                    if is_dir {
                        ui.label(egui::RichText::new(format!("{indent}📁 {name}")).color(muted));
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
                self.run_aegis(&["compile", "--app", &p], "compile");
            }
            if full(ui, "Test").clicked() {
                let p = proj.clone();
                self.run_aegis(&["test", "--app", &p], "test");
            }
            ui.add_space(6.0);
            ui.label(egui::RichText::new("INSPECTOR — bundle / module").size(13.0).strong().color(accent));
            ui.text_edit_singleline(&mut self.insp_path).on_hover_text("Path to .apapplication or .apdrv");
            ui.horizontal(|ui| {
                if ui.button("Inspect (summary)").clicked() {
                    let p = self.insp_path.clone();
                    if !p.is_empty() {
                        self.insp_lines.clear();
                        self.insp_collect = true;
                        self.run_aegis(&["inspect", "--json", &p], "inspect");
                    }
                }
                if ui.button("Hexdump 512").clicked() {
                    let p = self.insp_path.clone();
                    if !p.is_empty() {
                        self.insp_lines.clear();
                        self.insp_collect = true;
                        self.run_aegis(&["inspect", "--hexdump", "512", &p], "hexdump");
                    }
                }
            });
            if !self.insp_lines.is_empty() {
                egui::ScrollArea::vertical().id_salt("inspector").max_height(130.0).show(ui, |ui| {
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
                    let parent = self.project_dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| self.sdk_root.clone());
                    let dest = parent.join(&name);
                    self.pending_new = Some(dest.clone());
                    let dest_s = dest.display().to_string();
                    let tpl = self.newapp_template.clone();
                    self.run_aegis(&["new", "app", &name, "--template", &tpl, "--dest", &dest_s], "new app");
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
                    let detected = std::path::Path::new(&self.ai_cmd).exists()
                        || std::env::var("PATH").unwrap_or_default().split(':').any(|d| std::path::Path::new(d).join(&self.ai_cmd).exists());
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
            egui::ScrollArea::vertical().id_salt("ai-chat").max_height(180.0).show(ui, |ui| {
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
        egui::TopBottomPanel::bottom("consoles").resizable(true).default_height(250.0).min_height(140.0)
            .frame(egui::Frame::default().fill(egui::Color32::from_rgb(20, 16, 32)).inner_margin(egui::Margin::same(10.0)))
            .show(ctx, |ui| {
                ui.columns(2, |cols| {
                    cols[0].label(egui::RichText::new("OUTPUT — aegis actions").size(12.0).strong().color(accent));
                    egui::ScrollArea::vertical().id_salt("out").show(&mut cols[0], |ui| {
                        for line in &self.output {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace().size(12.0)).selectable(true));
                        }
                        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                    });
                    let dot = if self.qemu.is_some() { egui::Color32::from_rgb(74, 222, 128) } else { muted };
                    cols[1].horizontal(|ui| {
                        { let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover()); ui.painter().circle_filled(rect.center(), 5.0, dot); }
                        ui.label(egui::RichText::new("DEV OS SERIAL — live QEMU").size(12.0).strong().color(accent));
                        if ui.small_button("zyrix list").clicked() {
                            if let Some(q) = &self.qemu {
                                if let Some(tx) = &q.serial_tx {
                                    let _ = tx.send("zyrix list".to_string());
                                    self.serial_output.push("> zyrix list".into());
                                }
                            }
                        }
                        if ui.small_button("help").clicked() {
                            if let Some(q) = &self.qemu {
                                if let Some(tx) = &q.serial_tx {
                                    let _ = tx.send("help".to_string());
                                    self.serial_output.push("> help".into());
                                }
                            }
                        }
                    });
                    egui::ScrollArea::vertical().id_salt("ser").show(&mut cols[1], |ui| {
                        for line in &self.serial_output {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace().size(12.0)).selectable(true));
                        }
                        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                    });
                    cols[1].horizontal(|ui| {
                        let resp = ui.text_edit_singleline(&mut self.serial_input).on_hover_text("Type into the dev OS: zyrix list / launch <id> / y");
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            let line = self.serial_input.clone();
                            self.serial_input.clear();
                            if let Some(q) = &self.qemu {
                                if let Some(tx) = &q.serial_tx {
                                    let _ = tx.send(line.clone());
                                    self.serial_output.push(format!("> {line}"));
                                }
                            } else {
                                self.log("QEMU not running — boot the Dev OS first".into());
                            }
                        }
                        ui.label(egui::RichText::new("Enter sends to dev OS").color(muted).size(11.0));
                    });
                });
            });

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
                        }
                        if ui.small_button("x").on_hover_text("Close tab").clicked() {
                            to_close = Some(i);
                        }
                    }
                    if let Some(i) = to_close {
                        self.close_tab(i);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                                    let idx = self.active_tab.min(self.tabs.len() - 1);
                                    self.tabs[idx].text = text;
                                    self.tabs[idx].dirty = false;
                                    self.tabs[idx].external_changed = false;
                                    self.tabs[idx].deleted = false;
                                }
                                Err(e) => self.log(format!("reload {}: {e}", path.display())),
                            }
                        }
                        if ui.button("Keep mine").clicked() {
                            let idx = self.active_tab.min(self.tabs.len() - 1);
                            self.tabs[idx].external_changed = false;
                        }
                    });
                }
                // Find / replace bar
                ui.horizontal(|ui| {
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
                });
                ui.separator();
                if self.tabs.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(120.0);
                        ui.label(egui::RichText::new("Purple Studio").size(34.0).strong().color(accent));
                        ui.label(egui::RichText::new("Open a source file from the Project panel").size(16.0).color(muted));
                        ui.label(egui::RichText::new("then Build, Compile to Dev OS image, and Boot Dev OS to run it live").color(muted));
                    });
                } else {
                    let active = self.active_tab.min(self.tabs.len() - 1);
                    let before = self.tabs[active].text.clone();
                    egui::ScrollArea::vertical().id_salt("editor").show(ui, |ui| {
                        let tab_text = self.tabs[active].text.clone();
                        let mut text = tab_text;
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .font(egui::FontId::monospace(13.5))
                                .desired_rows(28)
                                .desired_width(f32::INFINITY)
                                .layouter(&mut |ui: &egui::Ui, text: &str, wrap_width: f32| {
                                    highlight_layout(ui, text, wrap_width)
                                }),
                        );
                        if text != before {
                            self.tabs[active].text = text;
                            self.tabs[active].dirty = true;
                        }
                        let _ = resp;
                    });
                }
            });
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
    let font_id = egui::FontId::monospace(13.5);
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
        // Simple per-line tokenizer (comments/strings consume the rest/word).
        let bytes = line.as_bytes();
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
        while i < bytes.len() {
            let c = bytes[i] as char;
            if line[i..].starts_with("//") || (c == '#' && i == 0) {
                flush_word(&mut job, &mut word);
                job.append(&line[i..], 0.0, fmt(com_color));
                break;
                break;
            } else if c == '"' {
                flush_word(&mut job, &mut word);
                let mut j = i + 1;
                while j < bytes.len() {
                    if bytes[j] == b'\\' {
                        j += 2;
                        continue;
                    }
                    if bytes[j] == b'"' {
                        j += 1;
                        break;
                    }
                    j += 1;
                }
                let j = j.min(bytes.len());
                job.append(&line[i..j], 0.0, fmt(str_color));
                i = j;
            } else if c.is_alphanumeric() || c == '_' {
                word.push(c);
                i += 1;
            } else {
                flush_word(&mut job, &mut word);
                job.append(&line[i..i + 1], 0.0, fmt(default_color));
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
}

fn main() -> eframe::Result<()> {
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
        let seed_bundle = app
            .sdk_root
            .parent()
            .map(|pp| pp.join("PurpleOS-Aegis_64/build/applications/purple.files.apapplication"))
            .unwrap_or_default();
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1500.0, 950.0]),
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
        assert!(a.term_lines.iter().any(|l| l == "[AppDev]"), "{:?}", &a.term_lines[..a.term_lines.len().min(6)]);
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
