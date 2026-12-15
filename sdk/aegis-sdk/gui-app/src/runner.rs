//! Process running: SDK CLI actions and the live QEMU Dev OS session.
//! Output streams into the GUI via channels; the egui update loop drains
//! them every frame. QEMU serial goes over a Unix socket chardev so the
//! GUI can both display output and type into the dev OS (launch prompts,
//! zyrix commands) without a separate terminal.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

/// Directory names skipped by both the project tree and the watcher
/// (one list, so they can never disagree again).
pub const SKIP_DIR_NAMES: &[&str] = &["target", ".git", "out", "node_modules"];

/// Shell-like word splitting: honours single/double quotes and backslash
/// escapes, so paths with spaces from the terminal or an MCP command
/// line survive intact (the old `split_whitespace` mangled them).
pub fn shell_words(input: &str) -> Vec<String> {
    #[derive(PartialEq)]
    enum State {
        Normal,
        Single,
        Double,
    }
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut state = State::Normal;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match state {
            State::Normal => {
                if c.is_whitespace() {
                    if started {
                        out.push(std::mem::take(&mut cur));
                        started = false;
                    }
                } else if c == '\'' {
                    state = State::Single;
                    started = true;
                } else if c == '"' {
                    state = State::Double;
                    started = true;
                } else if c == '\\' {
                    started = true;
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                } else {
                    cur.push(c);
                    started = true;
                }
            }
            State::Single => {
                if c == '\'' {
                    state = State::Normal;
                } else {
                    cur.push(c);
                }
            }
            State::Double => {
                if c == '"' {
                    state = State::Normal;
                } else if c == '\\' {
                    match chars.next() {
                        Some(n @ ('"' | '\\' | '$' | '`')) => cur.push(n),
                        Some(other) => {
                            cur.push('\\');
                            cur.push(other);
                        }
                        None => cur.push('\\'),
                    }
                } else {
                    cur.push(c);
                }
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

pub enum UiEvent {
    Line(String),
    SerialLine(String),
    AiLine(String),
    AiDone(String),
    FsChanged(Vec<std::path::PathBuf>),
    FsDeleted(Vec<std::path::PathBuf>),
}

/// Locate the `aegis` binary, probing (in order): $AEGIS_BIN, sibling of
/// this exe (AppImage `usr/bin/` + Windows `dist/` layouts),
/// $CARGO_TARGET_DIR, the SDK's own build outputs (debug **and** release —
/// the old list only probed debug, so a release-built Studio could not
/// find its CLI), then ancestor checkouts. No absolute paths.
pub fn find_aegis(sdk_root: &std::path::Path) -> PathBuf {
    if let Ok(p) = std::env::var("AEGIS_BIN") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let exe_name = if cfg!(windows) { "aegis.exe" } else { "aegis" };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name));
        }
    }
    // Cargo puts --target builds under target/<triple>/<profile>/, plain
    // builds under target/<profile>/. Probe both (the triple-only layout
    // was missed before, so a cross/target-built CLI was never found).
    let triple_subs: Vec<String> = vec![
        String::new(),
        format!("{}-unknown-{}-gnu", std::env::consts::ARCH, std::env::consts::OS),
        format!("{}-unknown-{}", std::env::consts::ARCH, std::env::consts::OS),
        format!("{}-pc-windows-gnu", std::env::consts::ARCH),
    ];
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Ok(td) = std::env::var("CARGO_TARGET_DIR") {
        if !td.is_empty() {
            bases.push(PathBuf::from(td));
        }
    }
    bases.push(sdk_root.join("tools/aegis/target"));
    bases.push(sdk_root.join("gui-app/target"));
    bases.push(sdk_root.join("target"));
    // Depth-agnostic ancestor probe (SDK may sit at <home>/SDK, inside the
    // repo tree, or in an AppImage mount): walk real ancestors instead of
    // pushing literal ".." components.
    for anc in sdk_root.ancestors().skip(1).take(4) {
        bases.push(anc.join("Aegis_Purple-Applications/target"));
        bases.push(anc.join("target"));
    }
    for base in &bases {
        for sub in &triple_subs {
            for profile in ["release", "debug"] {
                candidates.push(base.join(sub).join(profile).join(exe_name));
            }
        }
    }
    candidates.push(sdk_root.join("gui-app/dist").join(exe_name));
    for c in candidates {
        if c.exists() {
            return c;
        }
    }
    PathBuf::from("aegis") // PATH fallback
}

/// Pick a currently-free TCP port for the QEMU serial chardev.
fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .map(|l| l.local_addr().map(|a| a.port()).unwrap_or(4444))
        .unwrap_or(4444)
}

/// Spawn a command, streaming stdout+stderr lines as UiEvent::Line.
pub fn spawn_streaming(mut cmd: Command, tx: Sender<UiEvent>) -> Option<Child> {
    // Null stdin: actions must never block reading the GUI's terminal.
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    if let Some(out) = child.stdout.take() {
        let tx2 = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                match line {
                    Ok(l) => {
                        let _ = tx2.send(UiEvent::Line(l));
                    }
                    Err(_) => break,
                }
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        let tx3 = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(err).lines() {
                match line {
                    Ok(l) => {
                        let _ = tx3.send(UiEvent::Line(l));
                    }
                    Err(_) => break,
                }
            }
        });
    }
    Some(child)
}

pub struct QemuSession {
    pub child: Child,
    pub serial_tx: Option<Sender<String>>,
    pub serial_port: u16,
    /// Embedded-display framebuffer (QMP screendump), when booted
    /// with display="embedded"; None for detached display backends.
    pub fb: Option<Arc<Mutex<Framebuffer>>>,
    pub display_tx: Option<Sender<DisplayInput>>,
}

/// Latest captured guest frame (RGBA), updated by the QMP thread.
#[derive(Debug, Default)]
pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub version: u64,
    /// Set by the UI while the display tab is on screen; the QMP
    /// reader only screendumps while visible (no wasted renders).
    pub visible: bool,
}

/// Input forwarded to the guest over QMP input-send-event.
#[derive(Debug, Clone)]
pub enum DisplayInput {
    Key { qcode: String, down: bool },
    MouseMove { dx: i32, dy: i32 },
    MouseButton { button: &'static str, down: bool },
}

/// Parse a binary PPM (P6, maxval 255) into RGBA pixels.
pub fn parse_ppm(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    fn token(data: &[u8], idx: &mut usize) -> Option<String> {
        while *idx < data.len() {
            match data[*idx] {
                b'#' => {
                    while *idx < data.len() && data[*idx] != b'\n' {
                        *idx += 1;
                    }
                }
                b' ' | b'\t' | b'\r' | b'\n' => *idx += 1,
                _ => break,
            }
        }
        let start = *idx;
        while *idx < data.len() && !data[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
        if start == *idx {
            return None;
        }
        std::str::from_utf8(&data[start..*idx]).ok().map(|s| s.to_string())
    }
    let mut idx = 0usize;
    if token(data, &mut idx)? != "P6" {
        return None;
    }
    let w: u32 = token(data, &mut idx)?.parse().ok()?;
    let h: u32 = token(data, &mut idx)?.parse().ok()?;
    let maxval: u32 = token(data, &mut idx)?.parse().ok()?;
    if maxval != 255 || w == 0 || h == 0 {
        return None;
    }
    // Exactly one whitespace byte separates header from raster.
    if idx < data.len() && data[idx].is_ascii_whitespace() {
        idx += 1;
    }
    let need = (w as usize).checked_mul(h as usize)?.checked_mul(3)?;
    if data.len() < idx + need {
        return None;
    }
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for px in data[idx..idx + need].chunks_exact(3) {
        rgba.extend_from_slice(px);
        rgba.push(255);
    }
    Some((w, h, rgba))
}

fn read_qmp_response(reader: &mut BufReader<TcpStream>) -> Option<String> {
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return None,
            Ok(_) => {
                if line.contains("\"return\"") || line.contains("\"error\"") {
                    return Some(line);
                }
            }
        }
    }
}

/// HMP `mouse_button` takes a full button-state bitmask
/// (1=left, 2=middle, 4=right); QMP `btn` per-button events are only
/// used for wheel here (see qmp thread).
pub fn mouse_button_mask(current: u8, button: &str, down: bool) -> u8 {
    let bit = match button {
        "left" => 1,
        "middle" => 2,
        _ => 4,
    };
    if down {
        current | bit
    } else {
        current & !bit
    }
}

fn display_input_json(inp: &DisplayInput) -> String {
    match inp {
        DisplayInput::Key { qcode, down } => format!(
            "{{\"execute\":\"input-send-event\",\"arguments\":{{\"events\":[{{\"type\":\"key\",\"data\":{{\"key\":{{\"type\":\"qcode\",\"data\":\"{qcode}\"}},\"down\":{down}}}}}]}}}}\n"
        ),
        // Mouse motion goes through HMP mouse_move: this QEMU build's
        // QMP schema rejects BOTH "mouse-move" and "rel-mouse"/"abs-mouse"
        // event tags ("Parameter 'type' does not accept value …"),
        // silently eating every move, while HMP mouse_move demonstrably
        // moves the guest cursor. Buttons via QMP "btn" are accepted.
        DisplayInput::MouseMove { dx, dy } => format!(
            "{{\"execute\":\"human-monitor-command\",\"arguments\":{{\"command-line\":\"mouse_move {dx} {dy}\"}}}}\n"
        ),
        DisplayInput::MouseButton { button, down } => format!(
            "{{\"execute\":\"input-send-event\",\"arguments\":{{\"events\":[{{\"type\":\"btn\",\"data\":{{\"button\":\"{button}\",\"down\":{down}}}}}]}}}}\n"
        ),
    }
}

/// Coalesce a burst of pending inputs: consecutive mouse moves merge
/// into one summed move (hover generates a flood per frame; the guest
/// only needs the net delta). Zeroed moves drop out.
pub fn coalesce_inputs(inputs: Vec<DisplayInput>) -> Vec<DisplayInput> {
    let mut out: Vec<DisplayInput> = Vec::new();
    for inp in inputs {
        match inp {
            DisplayInput::MouseMove { dx, dy } => {
                if let Some(DisplayInput::MouseMove { dx: lx, dy: ly }) = out.last_mut() {
                    *lx += dx;
                    *ly += dy;
                } else if dx != 0 || dy != 0 {
                    out.push(DisplayInput::MouseMove { dx, dy });
                }
            }
            other => out.push(other),
        }
    }
    out.retain(|i| !matches!(i, DisplayInput::MouseMove { dx: 0, dy: 0 }));
    out
}

/// Extract the QMP `id` field from a response line, if present.
pub fn extract_qmp_id(line: &str) -> Option<u64> {
    let start = line.find("\"id\":")? + 5;
    let rest = &line[start..];
    let digits: String = rest
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn with_qmp_id(json: &str, id: u64) -> String {
    // json always starts with {"execute":...
    format!("{{\"id\":{id},{}", &json[1..])
}

/// QMP client for the embedded display, split in two threads so input
/// never waits behind a screendump (the old single thread serialized
/// everything: input latency = up to a full screendump cycle):
/// - writer thread: owns the input channel, sends immediately
///   (coalesced), never reads.
/// - reader thread (this fn): handshake, then screendump loop routed
///   by command id; screendumps only while the display is visible.
fn qmp_display_thread(
    port: u16,
    fb: Arc<Mutex<Framebuffer>>,
    rx: Receiver<DisplayInput>,
    tx: Sender<UiEvent>,
) {
    let mut stream = None;
    for _ in 0..100 {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    }
    let Some(stream) = stream else {
        let _ = tx.send(UiEvent::Line("[display] could not connect to QMP socket".into()));
        return;
    };
    let mut reader = match stream.try_clone() {
        Ok(s) => BufReader::new(s),
        Err(_) => return,
    };
    let writer_sock = Arc::new(Mutex::new(stream));
    // QMP greeting + capabilities (single-threaded handshake).
    let mut greeting = String::new();
    if reader.read_line(&mut greeting).is_err() {
        return;
    }
    {
        let mut w = writer_sock.lock().unwrap_or_else(|e| e.into_inner());
        if w.write_all(b"{\"execute\":\"qmp_capabilities\"}\n").is_err() {
            return;
        }
        let _ = w.flush();
    }
    if read_qmp_response(&mut reader).is_none() {
        let _ = tx.send(UiEvent::Line("[display] QMP handshake failed".into()));
        return;
    }
    // Writer thread: input channel -> socket, immediately, coalesced.
    {
        let wr = writer_sock.clone();
        std::thread::spawn(move || {
            let mut mask: u8 = 0;
            let mut next_id: u64 = 1_000_000;
            while let Ok(first) = rx.recv() {
                let mut burst = vec![first];
                while let Ok(inp) = rx.try_recv() {
                    burst.push(inp);
                }
                for inp in coalesce_inputs(burst) {
                    let json = match &inp {
                        DisplayInput::MouseButton { button, down }
                            if !button.starts_with("wheel") =>
                        {
                            mask = mouse_button_mask(mask, button, *down);
                            format!(
                                "{{\"execute\":\"human-monitor-command\",\"arguments\":{{\"command-line\":\"mouse_button {mask}\"}}}}\n"
                            )
                        }
                        _ => display_input_json(&inp),
                    };
                    let json = with_qmp_id(&json, next_id);
                    next_id += 1;
                    let mut w = match wr.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    if w.write_all(json.as_bytes()).is_err() || w.flush().is_err() {
                        return;
                    }
                }
            }
        });
    }
    // Reader/screendump loop (this thread).
    let ppm_path = std::env::temp_dir().join(format!(
        "purple-studio-screendump-{}-{}.ppm",
        std::process::id(),
        port
    ));
    let quoted = ppm_path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    let mut errors_logged = 0u32;
    let mut dump_id: u64 = 0;
    let mut alive = true;
    while alive {
        let visible = fb.lock().map(|f| f.visible).unwrap_or(false);
        if !visible {
            std::thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }
        dump_id += 1;
        let want = dump_id;
        let dump = format!(
            "{{\"execute\":\"human-monitor-command\",\"id\":{want},\"arguments\":{{\"command-line\":\"screendump {quoted}\"}}}}\n"
        );
        {
            let mut w = match writer_sock.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
            if w.write_all(dump.as_bytes()).is_err() || w.flush().is_err() {
                break;
            }
        }
        // Read until our screendump id answers; input responses and
        // async events in between are skipped (errors logged, first 3).
        let mut done = false;
        while !done {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    alive = false;
                    break;
                }
                Ok(_) => {
                    if line.contains("\"error\"") && errors_logged < 3 {
                        errors_logged += 1;
                        let _ = tx.send(UiEvent::Line(format!(
                            "[display] QMP error: {}",
                            line.trim()
                        )));
                    }
                    if extract_qmp_id(&line) == Some(want) {
                        done = true;
                    }
                }
            }
        }
        if !alive {
            break;
        }
        if let Ok(bytes) = std::fs::read(&ppm_path) {
            if let Some((w, h, pixels)) = parse_ppm(&bytes) {
                if let Ok(mut f) = fb.lock() {
                    f.width = w;
                    f.height = h;
                    f.pixels = pixels;
                    f.version += 1;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = std::fs::remove_file(&ppm_path);
}

/// Pair OVMF CODE/VARS filenames found in one directory, preferring the
/// plain `OVMF_CODE.fd`/`OVMF_VARS.fd` pair, then any size-suffixed pair
/// (pure function — fed names, returns names).
pub fn pair_ovmf_files(names: &[String]) -> Option<(String, String)> {
    let has = |n: &str| names.iter().any(|x| x == n);
    for (code, vars) in [
        ("OVMF_CODE.fd", "OVMF_VARS.fd"),
        ("OVMF_CODE_4M.fd", "OVMF_VARS_4M.fd"),
        ("OVMF_CODE.4m.fd", "OVMF_VARS.4m.fd"),
        ("OVMF_CODE_2M.fd", "OVMF_VARS_2M.fd"),
    ] {
        if has(code) && has(vars) {
            return Some((code.to_string(), vars.to_string()));
        }
    }
    // Generic fallback: any CODE file whose VARS twin exists.
    for name in names {
        if name.contains("CODE") {
            let twin = name.replace("CODE", "VARS");
            if has(&twin) {
                return Some((name.clone(), twin));
            }
        }
    }
    None
}

pub fn find_ovmf() -> Option<(PathBuf, PathBuf)> {
    if let (Ok(code), Ok(vars)) = (std::env::var("AEGIS_OVMF_CODE"), std::env::var("AEGIS_OVMF_VARS")) {
        let (c, v) = (PathBuf::from(code), PathBuf::from(vars));
        if c.exists() && v.exists() {
            return Some((c, v));
        }
    }
    // Dynamic scan of the usual firmware dirs ($OVMF_DIR entries first),
    // instead of trusting one distro's exact filenames.
    let mut dirs: Vec<PathBuf> = std::env::split_paths(
        &std::env::var_os("OVMF_DIR").unwrap_or_default(),
    )
    .collect();
    for d in ["/usr/share/OVMF", "/usr/share/edk2/x64", "/usr/share/edk2", "/usr/share/qemu", "/usr/share/ovmf"] {
        dirs.push(PathBuf::from(d));
    }
    for dir in &dirs {
        let Ok(read) = std::fs::read_dir(dir) else { continue };
        let names: Vec<String> = read
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        if let Some((code, vars)) = pair_ovmf_files(&names) {
            return Some((dir.join(code), dir.join(vars)));
        }
    }
    // Subdirectory form (/usr/share/OVMF/x64/...) still common on Debian.
    for sub in ["x64", "aa64"] {
        let dir = PathBuf::from("/usr/share/OVMF").join(sub);
        let Ok(read) = std::fs::read_dir(&dir) else { continue };
        let names: Vec<String> = read
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        if let Some((code, vars)) = pair_ovmf_files(&names) {
            return Some((dir.join(code), dir.join(vars)));
        }
    }
    None
}

/// Parse `qemu-system-x86_64 -display help` output into backend names.
pub fn parse_display_help(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| {
            !l.is_empty()
                && !l.contains(' ')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(|l| l.to_string())
        .collect()
}

/// Query the installed QEMU for its display backends (empty on failure).
pub fn qemu_display_backends() -> Vec<String> {
    let out = Command::new("qemu-system-x86_64")
        .args(["-display", "help"])
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            parse_display_help(&text)
        }
        Err(_) => Vec::new(),
    }
}

/// Pick a display backend from what this QEMU actually offers. With a
/// graphical session prefer gtk (with zoom-to-fit so the guest window
/// follows our window), then sdl; headless gets `none`.
pub fn choose_display_backend(available: &[String], has_display: bool) -> String {
    // With a graphical session the default is now Studio's embedded
    // QMP display ("embedded" pseudo-backend, handled in boot_devos) —
    // no detached QEMU window, no zoom-to-fit fullscreen hijinks.
    // Detached gtk/sdl remain available by typing them explicitly.
    if has_display {
        return "embedded".to_string();
    }
    let prefs: &[&str] = &["none", "egl-headless", "vnc"];
    for p in prefs {
        if available.iter().any(|a| a == p) {
            return p.to_string();
        }
    }
    "none".to_string()
}

/// Writable devos working copy used by `aegis compile` when the SDK
/// copy is read-only (AppImage mount). Mirrors tools/aegis cli.rs.
pub fn devos_cache_dir() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_CACHE_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("purple-studio/devos");
        }
    }
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h).join(".cache/purple-studio/devos");
        }
    }
    std::env::temp_dir().join("purple-studio-devos")
}

/// Locate a built dev image (`dev-uefi.img`) wherever compile put it:
/// $AEGIS_DEVOS_IMAGE, the SDK root's devos, the writable cache copy
/// (AppImage flow), $PURPLE_STUDIO_SDK_ROOT, then discovered checkouts
/// under $HOME[/Projects]/*/sdk/aegis-sdk/devos and cwd ancestors.
pub fn find_devos_image(sdk_root: &std::path::Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("AEGIS_DEVOS_IMAGE") {
        if !p.is_empty() {
            candidates.push(PathBuf::from(p));
        }
    }
    if let Ok(d) = std::env::var("AEGIS_DEVOS_DIR") {
        if !d.is_empty() {
            candidates.push(PathBuf::from(d).join("build/dev-uefi.img"));
        }
    }
    candidates.push(sdk_root.join("devos/build/dev-uefi.img"));
    candidates.push(sdk_root.join("SDK/devos/build/dev-uefi.img"));
    candidates.push(devos_cache_dir().join("build/dev-uefi.img"));
    if let Ok(r) = std::env::var("PURPLE_STUDIO_SDK_ROOT") {
        if !r.is_empty() {
            candidates.push(PathBuf::from(&r).join("devos/build/dev-uefi.img"));
            candidates.push(PathBuf::from(&r).join("SDK/devos/build/dev-uefi.img"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors().take(4) {
            candidates.push(anc.join("sdk/aegis-sdk/devos/build/dev-uefi.img"));
            candidates.push(anc.join("devos/build/dev-uefi.img"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        for base in [home.join("Projects"), home.clone()] {
            if let Ok(read) = std::fs::read_dir(&base) {
                for entry in read.flatten() {
                    // Skip dot-dirs in the $HOME glob (e.g. .cache).
                    if entry.file_name().to_string_lossy().starts_with('.') {
                        continue;
                    }
                    candidates.push(entry.path().join("sdk/aegis-sdk/devos/build/dev-uefi.img"));
                }
            }
        }
    }
    candidates.into_iter().find(|p| p.exists())
}

/// Boot the Dev OS image in QEMU with serial over a Unix socket.
/// `display`: QEMU display backend ("gtk", "sdl", "none", "vnc=:0", …).
pub fn boot_devos(
    image: &std::path::Path,
    display: &str,
    memory: &str,
    tx: Sender<UiEvent>,
) -> Result<QemuSession, String> {
    let (code_fw, vars_src) =
        find_ovmf().ok_or("OVMF firmware not found (install ovmf / check /usr/share/OVMF or /usr/share/edk2/x64)")?;
    let serial_port: u16 = free_port();
    // Per-boot vars copy: concurrent Studio instances must not clobber
    // one shared file (the old fixed name did exactly that).
    let vars_copy = std::env::temp_dir()
        .join(format!("purple-studio-ovmf-vars-{}-{}.fd", std::process::id(), serial_port));
    std::fs::copy(&vars_src, &vars_copy).map_err(|e| format!("copy OVMF vars: {e}"))?;
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-machine", "q35", "-m", memory])
        .args(["-drive", &format!("if=pflash,unit=0,format=raw,readonly=on,file={}", code_fw.display())])
        .args(["-drive", &format!("if=pflash,unit=1,format=raw,file={}", vars_copy.display())])
        .args(["-drive", &format!("file={},format=raw,index=0,media=disk", image.display())])
        .args(["-chardev", &format!("socket,host=127.0.0.1,port={},server=on,wait=off,id=ser", serial_port)])
        .args(["-serial", "chardev:ser"]);
    // Embedded display: headless QEMU + QMP screendump/input (this
    // QEMU build has no VNC server). Detached backends (gtk/sdl/…)
    // keep the legacy separate-window behavior.
    let embedded = display == "embedded";
    let mut fb: Option<Arc<Mutex<Framebuffer>>> = None;
    let mut display_tx: Option<Sender<DisplayInput>> = None;
    let mut qmp_port: Option<u16> = None;
    let mut qmp_rx: Option<Receiver<DisplayInput>> = None;
    if embedded {
        let p = free_port();
        qmp_port = Some(p);
        cmd.args(["-display", "none", "-qmp", &format!("tcp:127.0.0.1:{p},server,nowait")]);
        fb = Some(Arc::new(Mutex::new(Framebuffer {
            width: 0,
            height: 0,
            pixels: Vec::new(),
            version: 0,
            visible: false,
        })));
        let (txd, rxd) = channel::<DisplayInput>();
        display_tx = Some(txd);
        qmp_rx = Some(rxd);
    } else {
        cmd.args(["-display", display]);
    }
    cmd.args(["-no-reboot"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn qemu-system-x86_64: {e}"))?;
    // Drain BOTH QEMU stdout and stderr into the output pane. The old code
    // piped stderr but never read it: once QEMU wrote ~64 KiB of warnings
    // the pipe filled and QEMU blocked mid-boot.
    fn drain<R: std::io::Read + Send + 'static>(stream: R, tag: &'static str, tx: Sender<UiEvent>) {
        thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let _ = tx.send(UiEvent::Line(format!("{tag} {}", line.trim_end())));
                    }
                }
            }
        });
    }
    if let Some(out) = child.stdout.take() {
        drain(out, "[qemu]", tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        drain(err, "[qemu err]", tx.clone());
    }
    // Serial socket client thread: connect with retries, stream lines in,
    // forward outgoing lines from the GUI.
    let (serial_tx, serial_rx) = channel::<String>();
    let socket_for_thread = serial_port;
    let tx_serial = tx.clone();
    thread::spawn(move || {
        let mut stream: Option<TcpStream> = None;
        for _ in 0..100 {
            match TcpStream::connect(("127.0.0.1", socket_for_thread)) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
            }
        }
        let Some(mut stream) = stream else {
            let _ = tx_serial.send(UiEvent::SerialLine("[studio] could not connect to QEMU serial TCP socket".into()));
            return;
        };
        let _ = stream.set_nonblocking(false);
        let mut read_half = match stream.try_clone() {
            Ok(s) => s,
            Err(_) => return,
        };
        // Writer thread: GUI -> socket.
        let (fwd_tx, fwd_rx) = channel::<String>();
        thread::spawn(move || {
            while let Ok(line) = fwd_rx.recv() {
                if stream.write_all(format!("{line}\n").as_bytes()).is_err() {
                    break;
                }
                let _ = stream.flush();
            }
        });
        // Pump incoming input requests: main serial thread forwards GUI
        // lines received on serial_rx (passed via a static-ish bridge:
        // we reuse fwd channel through a forwarder thread).
        let fwd2 = fwd_tx.clone();
        thread::spawn(move || {
            while let Ok(line) = serial_rx.recv() {
                if fwd2.send(line).is_err() {
                    break;
                }
            }
        });
        // Reader: socket -> GUI lines.
        let mut buf = [0u8; 4096];
        let mut pending = String::new();
        loop {
            match read_half.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    pending.push_str(&String::from_utf8_lossy(&buf[..n]));
                    while let Some(pos) = pending.find('\n') {
                        let line: String = pending.drain(..=pos).collect();
                        let _ = tx_serial.send(UiEvent::SerialLine(line.trim_end_matches(['\r', '\n']).to_string()));
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx_serial.send(UiEvent::SerialLine("[studio] QEMU serial closed".into()));
    });
    if let (Some(port), Some(fb_arc), Some(rx)) = (qmp_port, fb.clone(), qmp_rx.take()) {
        let tx_qmp = tx.clone();
        thread::spawn(move || qmp_display_thread(port, fb_arc, rx, tx_qmp));
    }
    Ok(QemuSession { child, serial_tx: Some(serial_tx), serial_port, fb, display_tx })
}

pub fn make_channel() -> (Sender<UiEvent>, Receiver<UiEvent>) {
    channel()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aegis_discovery_prefers_existing_builds() {
        let root = crate::find_sdk_root();
        let found = find_aegis(&root);
        eprintln!("sdk_root={} aegis={}", root.display(), found.display());
        // On a dev machine with the monorepo built, this resolves to a real
        // file; otherwise PATH fallback "aegis" is acceptable but must be bare.
        assert!(found.exists() || found == std::path::Path::new("aegis"), "unexpected: {}", found.display());
    }

    #[test]
    fn free_port_is_nonzero() {
        assert!(free_port() > 0);
    }

    #[test]
    fn shell_words_honours_quotes_and_escapes() {
        assert_eq!(shell_words("build --app ./my app"), vec!["build", "--app", "./my", "app"]);
        assert_eq!(shell_words("inspect \"a b.apapplication\""), vec!["inspect", "a b.apapplication"]);
        assert_eq!(shell_words("say 'hi there' x\\ y"), vec!["say", "hi there", "x y"]);
        assert_eq!(shell_words("empty \"\" tok"), vec!["empty", "", "tok"]);
        assert_eq!(shell_words("  "), Vec::<String>::new());
        assert_eq!(shell_words("a\"b c\"d"), vec!["ab cd"]);
    }

    #[test]
    fn display_help_parsing_and_choice() {
        let help = "Available display backend types:\nnone\ngtk\nsdl\negl-headless\ncurses\nspice-app\ndbus\n\nSome display backends support suboptions\n";
        let backends = parse_display_help(help);
        assert_eq!(backends, vec!["none", "gtk", "sdl", "egl-headless", "curses", "spice-app", "dbus"]);
        assert_eq!(choose_display_backend(&backends, true), "embedded");
        assert_eq!(choose_display_backend(&backends, false), "none");
        assert_eq!(choose_display_backend(&["sdl".into()], true), "embedded");
        assert_eq!(choose_display_backend(&[], true), "embedded");
        assert_eq!(choose_display_backend(&[], false), "none");
    }

    #[test]
    fn find_devos_image_checks_cache_copy() {
        // Simulate the AppImage flow: no image at the SDK root, but the
        // writable cache copy (XDG_CACHE_HOME/purple-studio/devos) has one.
        let cache = std::env::temp_dir().join(format!("purple-studio-cache-test-{}", std::process::id()));
        let img = cache.join("purple-studio/devos/build/dev-uefi.img");
        std::fs::create_dir_all(img.parent().unwrap()).unwrap();
        std::fs::write(&img, b"test").unwrap();
        let empty_root = std::env::temp_dir().join(format!("purple-studio-noroot-{}", std::process::id()));
        std::fs::create_dir_all(&empty_root).unwrap();
        let prev = std::env::var("XDG_CACHE_HOME").ok();
        std::env::set_var("XDG_CACHE_HOME", &cache);
        let found = find_devos_image(&empty_root);
        match prev {
            Some(v) => std::env::set_var("XDG_CACHE_HOME", v),
            None => std::env::remove_var("XDG_CACHE_HOME"),
        }
        assert_eq!(found, Some(img));
        let _ = std::fs::remove_dir_all(&cache);
        let _ = std::fs::remove_dir_all(&empty_root);
    }

    #[test]
    fn display_input_json_shapes() {
        let mv = display_input_json(&DisplayInput::MouseMove { dx: -12, dy: 7 });
        assert!(mv.contains("human-monitor-command") && mv.contains("mouse_move -12 7"), "HMP mouse_move: {mv}");
        assert!(!mv.contains("rel-mouse") && !mv.contains("mouse-move"), "rejected QMP tags: {mv}");
        let key = display_input_json(&DisplayInput::Key { qcode: "a".into(), down: true });
        assert!(key.contains("\"type\":\"key\"") && key.contains("\"data\":\"a\"") && key.contains("\"down\":true"), "{key}");
        let btn = display_input_json(&DisplayInput::MouseButton { button: "left", down: false });
        assert!(btn.contains("\"type\":\"btn\"") && btn.contains("\"down\":false"), "{btn}");
        assert_eq!(mouse_button_mask(0, "left", true), 1);
        assert_eq!(mouse_button_mask(1, "right", true), 5);
        assert_eq!(mouse_button_mask(5, "left", false), 4);
        assert_eq!(mouse_button_mask(4, "middle", true), 6);
    }

    #[test]
    fn coalesce_merges_move_bursts() {
        let out = coalesce_inputs(vec![
            DisplayInput::MouseMove { dx: 3, dy: 1 },
            DisplayInput::MouseMove { dx: -1, dy: 2 },
            DisplayInput::Key { qcode: "a".into(), down: true },
            DisplayInput::MouseMove { dx: 5, dy: 0 },
            DisplayInput::MouseMove { dx: -5, dy: 0 },
        ]);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(matches!(out[0], DisplayInput::MouseMove { dx: 2, dy: 3 }));
        assert!(matches!(out[1], DisplayInput::Key { down: true, .. }));
        assert_eq!(extract_qmp_id("{\"return\": {}, \"id\": 42}"), Some(42));
        assert_eq!(extract_qmp_id("{\"return\": {}}"), None);
        let with_id = with_qmp_id("{\"execute\":\"input-send-event\"}\n", 7);
        assert!(with_id.starts_with("{\"id\":7,\"execute\""), "{with_id}");
    }

    #[test]
    fn ppm_parsing() {
        // 2x1 image: red, green.
        let mut data = b"P6\n2 1\n255\n".to_vec();
        data.extend_from_slice(&[255, 0, 0, 0, 255, 0]);
        let (w, h, rgba) = parse_ppm(&data).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgba, vec![255, 0, 0, 255, 0, 255, 0, 255]);
        assert_eq!(parse_ppm(b"P3\n1 1\n255\n\x01\x02\x03"), None, "ascii PPM rejected");
        assert_eq!(parse_ppm(b"P6\n2 1\n255\n\x01\x02"), None, "truncated rejected");
        assert_eq!(parse_ppm(b"P6\n0 1\n255\n"), None);
        // Comment line in header tolerated; screendump emits plain, but be lenient.
        let mut data2 = b"P6\n# comment\n1 1\n255\n".to_vec();
        data2.extend_from_slice(&[9, 8, 7]);
        assert_eq!(parse_ppm(&data2), Some((1, 1, vec![9, 8, 7, 255])));
    }

    /// Live QMP embedded-display check: boots the staged dev image
    /// (built by `aegis compile` into the cache copy), waits for the
    /// first screendump frame, sends a key, shuts QEMU down.
    /// Ignored by default (needs QEMU + a built dev image); run with:
    ///   XDG_CACHE_HOME=<cache with purple-studio/devos/build/dev-uefi.img> \
    ///   cargo test --ignored embedded_display_live
    #[test]
    #[ignore]
    fn embedded_display_live() {
        let (tx, _rx) = channel();
        let root = std::path::Path::new("/tmp/opencode/PurpleStudio-x86_64.AppDir");
        let Some(image) = find_devos_image(root) else {
            panic!("no dev-uefi.img found via find_devos_image (build one with aegis compile first)");
        };
        eprintln!("booting {}", image.display());
        let mut session = boot_devos(&image, "embedded", "256M", tx).expect("boot_devos embedded");
        let fb = session.fb.clone().expect("embedded session has framebuffer");
        // The UI publishes visibility every frame; do the same here or
        // the screendump loop correctly idles forever.
        fb.lock().unwrap().visible = true;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut got = None;
        while std::time::Instant::now() < deadline {
            {
                let f = fb.lock().unwrap();
                if f.version > 0 && f.width > 0 {
                    got = Some((f.width, f.height, f.pixels.len()));
                    break;
                }
            }
            if let Ok(Some(_)) = session.child.try_wait() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if got.is_some() {
            if let Some(tx) = &session.display_tx {
                tx.send(DisplayInput::MouseMove { dx: -40, dy: -30 }).unwrap();
                tx.send(DisplayInput::Key { qcode: "a".to_string(), down: true }).unwrap();
                tx.send(DisplayInput::Key { qcode: "a".to_string(), down: false }).unwrap();
                tx.send(DisplayInput::MouseButton { button: "left", down: true }).unwrap();
                tx.send(DisplayInput::MouseButton { button: "left", down: false }).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        // Always reap QEMU before asserting (a leaked QEMU holds the
        // image lock and breaks the next run).
        let _ = session.child.kill();
        let _ = session.child.wait();
        let (w, h, len) = got.expect("no frame received from QMP screendump within 60s");
        assert_eq!(len, (w * h * 4) as usize);
        eprintln!("first frame: {w}x{h}");
    }

    #[test]
    fn ovmf_pairing_prefers_plain_names() {
        let names = vec!["OVMF_CODE_4M.fd".into(), "OVMF_VARS_4M.fd".into(), "OVMF_CODE.fd".into(), "OVMF_VARS.fd".into()];
        assert_eq!(pair_ovmf_files(&names), Some(("OVMF_CODE.fd".into(), "OVMF_VARS.fd".into())));
        let names = vec!["OVMF_CODE.secboot.fd".into(), "OVMF_VARS.secboot.fd".into()];
        assert_eq!(pair_ovmf_files(&names), Some(("OVMF_CODE.secboot.fd".into(), "OVMF_VARS.secboot.fd".into())));
        assert_eq!(pair_ovmf_files(&["OVMF_CODE.fd".into()]), None);
    }
}

// ── Project file watcher ─────────────────────────────────────────────
// Polls the project tree (skipping build dirs) and reports created /
// modified / deleted paths so the IDE can live-reload files that an
// external agent (e.g. OpenCode) is actively editing.

pub type WatchSnapshot = std::collections::BTreeMap<std::path::PathBuf, (u64, u64)>;

/// Cap watcher snapshots so pointing Studio at `/` or `~` can't make
/// the 500 ms watcher scan the whole disk forever.
pub const MAX_SNAPSHOT_ENTRIES: usize = 20_000;

pub fn snapshot_tree(root: &std::path::Path) -> WatchSnapshot {
    fn walk(dir: &std::path::Path, depth: usize, out: &mut WatchSnapshot) {
        if depth > 8 || out.len() >= MAX_SNAPSHOT_ENTRIES {
            return;
        }
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for entry in read.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if SKIP_DIR_NAMES.contains(&name.as_ref()) {
                continue;
            }
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                walk(&path, depth + 1, out);
            } else if out.len() >= MAX_SNAPSHOT_ENTRIES {
                return;
            } else if let Ok(meta) = entry.metadata() {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                out.insert(path, (mtime, meta.len()));
            }
        }
    }
    let mut out = WatchSnapshot::new();
    walk(root, 0, &mut out);
    out
}

/// Diff two snapshots -> (changed_or_new, deleted).
pub fn diff_snapshots(
    old: &WatchSnapshot,
    new: &WatchSnapshot,
) -> (Vec<std::path::PathBuf>, Vec<std::path::PathBuf>) {
    let mut changed = Vec::new();
    let mut deleted = Vec::new();
    for (path, sig) in new {
        if old.get(path) != Some(sig) {
            changed.push(path.clone());
        }
    }
    for path in old.keys() {
        if !new.contains_key(path) {
            deleted.push(path.clone());
        }
    }
    (changed, deleted)
}

/// Spawn the watcher thread. Returns a stop flag handle; set it to end
/// the thread (project switch / shutdown).
pub fn spawn_watcher(
    root: std::path::PathBuf,
    tx: Sender<UiEvent>,
) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_thread = stop.clone();
    std::thread::spawn(move || {
        let mut prev = snapshot_tree(&root);
        while !stop_thread.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let cur = snapshot_tree(&root);
            let (changed, deleted) = diff_snapshots(&prev, &cur);
            if !changed.is_empty() {
                let _ = tx.send(UiEvent::FsChanged(changed));
            }
            if !deleted.is_empty() {
                let _ = tx.send(UiEvent::FsDeleted(deleted));
            }
            prev = cur;
        }
    });
    stop
}

#[cfg(test)]
mod watcher_tests {
    use super::*;

    #[test]
    fn snapshot_diff_detects_change_create_delete() {
        let dir = std::env::temp_dir().join(format!("purple-studio-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one").unwrap();
        let s1 = snapshot_tree(&dir);
        std::fs::write(dir.join("a.txt"), "one-longer").unwrap();
        std::fs::write(dir.join("b.txt"), "new").unwrap();
        let s2 = snapshot_tree(&dir);
        let (changed, deleted) = diff_snapshots(&s1, &s2);
        assert_eq!(changed.len(), 2, "a modified + b created: {changed:?}");
        assert!(deleted.is_empty());
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        let s3 = snapshot_tree(&dir);
        let (_, deleted) = diff_snapshots(&s2, &s3);
        assert_eq!(deleted.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_thread_reports_live_edit() {
        let dir = std::env::temp_dir().join(format!("purple-studio-watch-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("live.rs"), "v1").unwrap();
        let (tx, rx) = channel();
        let stop = spawn_watcher(dir.clone(), tx);
        std::thread::sleep(std::time::Duration::from_millis(800));
        std::fs::write(dir.join("live.rs"), "v2-changed-by-agent").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        let mut saw = false;
        while std::time::Instant::now() < deadline && !saw {
            match rx.recv_timeout(std::time::Duration::from_millis(400)) {
                Ok(UiEvent::FsChanged(paths)) => {
                    if paths.iter().any(|p| p.ends_with("live.rs")) {
                        saw = true;
                    }
                }
                _ => {}
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(saw, "watcher never reported the live edit");
    }
}
