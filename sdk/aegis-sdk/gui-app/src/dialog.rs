//! Native folder/file selection.
//!
//! Resolution order (all discovered at runtime, nothing assumed):
//! 1. `$PURPLE_STUDIO_DIALOG` — a custom picker program (gets the initial
//!    path as its only argument; prints the chosen path on stdout).
//! 2. **XDG Desktop Portal** (`org.freedesktop.portal.FileChooser`) via
//!    `gdbus` — on KDE/Wayland this renders the real KDE file dialog
//!    (the `kde.portal` backend), on GNOME the GTK one, etc.
//! 3. `kdialog` (classic KDE CLI picker) if installed.
//! 4. `zenity` / `qarma` if installed.
//! 5. [`PickOutcome::Unavailable`] — the caller opens the built-in egui
//!    browser ([`BrowserState`]) which lists real files/folders from disk.
//!
//! All external dialogs run on a caller-owned thread; results come back
//! through a channel, so the egui loop never blocks on a dialog.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum PickOutcome {
    Selected(PathBuf),
    Cancelled,
    /// No native dialog could be shown; caller should fall back to the
    /// built-in browser. The message says what was tried.
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserMode {
    Folder,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Portal,
    Kdialog,
    Zenity,
    Qarma,
}

pub fn pick_folder(initial: &Path, title: &str) -> PickOutcome {
    pick(initial, title, true)
}

pub fn pick_file(initial: &Path, title: &str) -> PickOutcome {
    pick(initial, title, false)
}

fn pick(initial: &Path, title: &str, directory: bool) -> PickOutcome {
    if let Ok(custom) = std::env::var("PURPLE_STUDIO_DIALOG") {
        if !custom.trim().is_empty() {
            return run_simple(&custom, &[initial.to_string_lossy().into_owned()], directory);
        }
    }
    let portal_ok = portal_available();
    let debug = std::env::var_os("PURPLE_STUDIO_DIALOG_DEBUG").is_some();
    if debug {
        eprintln!("[dialog] portal_available={portal_ok}");
    }
    // `has_program` is injected so the selection logic is unit-testable.
    // Try backends in order: a portal failure (no session bus, backend
    // error) falls through to kdialog/zenity instead of giving up.
    let backends = ordered_backends(portal_ok, &|name| has_program(name));
    if backends.is_empty() {
        return PickOutcome::Unavailable(
            "no native dialog found (no portal/gdbus, kdialog, zenity or qarma on PATH)".into(),
        );
    }
    let mut tried: Vec<&str> = Vec::new();
    let mut last_err = String::new();
    for backend in backends {
        let (name, outcome) = match backend {
            Backend::Portal => ("portal", portal_pick(initial, title, directory).unwrap_or_else(PickOutcome::Unavailable)),
            Backend::Kdialog => ("kdialog", run_kdialog(initial, title, directory)),
            Backend::Zenity => ("zenity", run_zenity_like("zenity", initial, title, directory)),
            Backend::Qarma => ("qarma", run_zenity_like("qarma", initial, title, directory)),
        };
        tried.push(name);
        if debug {
            eprintln!("[dialog] backend {name} -> {outcome:?}");
        }
        match outcome {
            PickOutcome::Unavailable(e) => {
                last_err = e;
                continue;
            }
            other => return other,
        }
    }
    PickOutcome::Unavailable(format!(
        "no native dialog worked (tried: {}; last: {last_err})",
        tried.join(", ")
    ))
}

fn ordered_backends(portal_ok: bool, has: &dyn Fn(&str) -> bool) -> Vec<Backend> {
    let mut v = Vec::new();
    if portal_ok && has("python3") {
        v.push(Backend::Portal);
    }
    if has("kdialog") {
        v.push(Backend::Kdialog);
    }
    if has("zenity") {
        v.push(Backend::Zenity);
    }
    if has("qarma") {
        v.push(Backend::Qarma);
    }
    v
}

#[allow(dead_code)] // exercised by unit tests; pick() walks the full list
fn choose_backend(portal_ok: bool, has: &dyn Fn(&str) -> bool) -> Option<Backend> {
    ordered_backends(portal_ok, has).into_iter().next()
}

/// True if `name` resolves to an executable on PATH (or is an existing path).
pub fn has_program(name: &str) -> bool {
    let p = Path::new(name);
    if p.components().count() > 1 {
        return p.exists();
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|d| d.join(name).exists())
}

pub fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// XDG user dirs (Documents/Downloads/...) without hardcoding locales:
/// `$XDG_DOCUMENTS_DIR` etc. when set, else `~/Documents` if it exists.
pub fn user_dir(kind: &str) -> PathBuf {
    let var = format!("XDG_{kind}_DIR");
    if let Ok(d) = std::env::var(&var) {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    home_dir().join(match kind {
        "DOCUMENTS" => "Documents",
        "DOWNLOAD" => "Downloads",
        "PICTURES" => "Pictures",
        "MUSIC" => "Music",
        "VIDEOS" => "Videos",
        _ => ".",
    })
}

fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Option<std::process::Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

fn portal_available() -> bool {
    if !has_program("gdbus") {
        return false;
    }
    let mut version_cmd = Command::new("gdbus");
    version_cmd.args([
        "call",
        "--session",
        "--dest",
        "org.freedesktop.portal.Desktop",
        "--object-path",
        "/org/freedesktop/portal/desktop",
        "--method",
        "org.freedesktop.DBus.Properties.Get",
        "org.freedesktop.portal.FileChooser",
        "version",
    ]);
    let out = run_with_timeout(version_cmd, Duration::from_secs(3));
    matches!(out, Some(o) if o.status.success())
}

/// Embedded portal client. A portal request is bound to the D-Bus
/// connection that created it: a one-shot `gdbus call` process exits
/// right after returning the handle and the request is cancelled out
/// from under us. So the OpenFile call + Response wait run inside one
/// Python/Gio process that holds its session connection open (this is
/// the prototype verified against the KDE backend). Prints
/// `SELECTED <uri>` / `CANCELLED ...` / `TIMEOUT` as its last line.
const PORTAL_SCRIPT: &str = r##"
import os, sys, urllib.request
import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

title = sys.argv[1]
directory = sys.argv[2] == "1"
initial = sys.argv[3] if len(sys.argv) > 3 else ""

bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
proxy = Gio.DBusProxy.new_sync(
    bus, Gio.DBusProxyFlags.NONE, None,
    "org.freedesktop.portal.Desktop",
    "/org/freedesktop/portal/desktop",
    "org.freedesktop.portal.FileChooser", None)

state = {"handle": None, "done": False, "code": None, "uris": []}
loop = GLib.MainLoop()

def on_response(conn, sender, objpath, iface, signal, params, *rest):
    # NOTE: pygobject passes user_data as a 7th arg — a fixed 6-arg
    # callback raises TypeError, GLib swallows it, and this loop would
    # hang forever on user-cancel (the "dialog already open" bug).
    if iface != "org.freedesktop.portal.Request" or signal != "Response":
        return
    if state["handle"] is not None and objpath != state["handle"]:
        return
    try:
        code, results = params.unpack()
        print("portal response code=%s keys=%s" % (code, list(results)),
              file=sys.stderr, flush=True)
        state["code"] = code
        if code == 0:
            # params.unpack() already converts values to native Python
            # objects (list/str/bytes) — calling .unpack() again on them
            # raised AttributeError, which we turned into "cancelled"
            # for every successful pick. Accept both shapes.
            def nat(v):
                return v.unpack() if hasattr(v, "unpack") else v
            uris = nat(results.get("uris")) if "uris" in results else []
            if uris:
                state["uris"] = list(uris)
            elif "current_folder" in results:
                cf = nat(results["current_folder"])
                if isinstance(cf, (bytes, bytearray)):
                    uri = cf.decode()
                elif isinstance(cf, (list, tuple)):
                    uri = bytes(cf).decode()
                else:
                    uri = str(cf)
                if uri:
                    state["uris"] = [uri]
    except Exception as e:
        print("response parse error:", e, file=sys.stderr, flush=True)
        state["code"] = 2
    state["done"] = True
    loop.quit()

bus.signal_subscribe(None,
                     "org.freedesktop.portal.Request", "Response",
                     None, None, Gio.DBusSignalFlags.NONE, on_response, None)

token = "purple_studio_%d" % os.getpid()
options = {
    "handle_token": GLib.Variant("s", token),
    "modal": GLib.Variant("b", True),
    "multiple": GLib.Variant("b", False),
    "accept_label": GLib.Variant("s", "Select"),
}
if directory:
    options["directory"] = GLib.Variant("b", True)
if initial:
    try:
        folder = initial if directory else os.path.dirname(initial)
        uri = "file://" + urllib.request.pathname2url(folder.rstrip("/") + "/")
        options["current_folder"] = GLib.Variant("ay", uri.encode())
    except Exception:
        pass

result = proxy.call_sync(
    "OpenFile",
    GLib.Variant("(ssa{sv})", ("", title, options)),
    Gio.DBusCallFlags.NONE, 15000, None)
state["handle"] = result.unpack()[0]
print("HANDLE", state["handle"], flush=True)

def on_timeout():
    loop.quit()
    return False
GLib.timeout_add_seconds(600, on_timeout)
loop.run()

if state["code"] == 0 and state["uris"]:
    print("SELECTED", state["uris"][0], flush=True)
elif state["code"] == 1:
    print("CANCELLED code=1", flush=True)
elif state["done"]:
    # code 2 = portal error (not a user cancel): Rust falls through to
    # the next dialog backend instead of reporting "cancelled".
    print("ERROR code=%s" % state["code"], flush=True)
else:
    print("TIMEOUT", flush=True)
"##;

/// Drive the portal FileChooser through the embedded Python/Gio
/// client (see PORTAL_SCRIPT). On KDE this opens the native KDE
/// dialog; on GNOME the GTK one.
fn portal_pick(initial: &Path, title: &str, directory: bool) -> Result<PickOutcome, String> {
    if !has_program("python3") {
        return Err("python3 not found (needed for the portal dialog)".into());
    }
    let script_path = std::env::temp_dir()
        .join(format!("purple-studio-portal-{}.py", std::process::id()));
    std::fs::write(&script_path, PORTAL_SCRIPT)
        .map_err(|e| format!("write portal script: {e}"))?;
    let debug = std::env::var_os("PURPLE_STUDIO_DIALOG_DEBUG").is_some();
    let output = Command::new("python3")
        .arg(&script_path)
        .arg(title)
        .arg(if directory { "1" } else { "0" })
        .arg(initial.to_string_lossy().into_owned())
        .stdin(Stdio::null())
        .output();
    let _ = std::fs::remove_file(&script_path);
    let output = output.map_err(|e| format!("spawn python3 portal client: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if debug {
        eprint!("[dialog] portal client stdout: {stdout}");
        eprint!("[dialog] portal client stderr: {}", String::from_utf8_lossy(&output.stderr));
    }
    if !output.status.success() {
        return Err(format!(
            "portal client failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    for line in stdout.lines() {
        if let Some(uri) = line.strip_prefix("SELECTED ") {
            return uri_to_path(uri.trim())
                .map(PickOutcome::Selected)
                .ok_or_else(|| format!("portal: bad uri {uri:?}"));
        }
        if line.starts_with("CANCELLED") {
            return Ok(PickOutcome::Cancelled);
        }
        if line.starts_with("ERROR") {
            return Err(format!("portal {line}"));
        }
        if line.starts_with("TIMEOUT") {
            return Err("portal dialog timed out".into());
        }
    }
    Err(format!("portal client produced no result: {stdout:?}"))
}

/// Extract the request object path from a gdbus call reply like
/// `(objectpath '/org/freedesktop/portal/desktop/request/1_42/abc',)`
/// (newer portals include the `/desktop` segment — match `/request/`).
#[allow(dead_code)] // kept for the gdbus-monitor format; tested below
pub fn parse_request_handle(text: &str) -> Option<String> {
    let req = text.find("/request/")?;
    let start = text[..req].rfind("/org").unwrap_or(req);
    let rest = &text[start..];
    let end = rest
        .find(|c: char| c == '\'' || c == '"' || c == ')' || c.is_whitespace())
        .unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

/// Scan accumulated `gdbus monitor` output for our request's Response.
/// Returns Some once the response code for `handle` has been seen.
#[allow(dead_code)]
pub fn parse_portal_response(buffer: &str, handle: &str) -> Option<PickOutcome> {
    let hpos = buffer.find(handle)?;
    let after = &buffer[hpos..];
    let rpos = after.find("Response")?;
    let segment = &after[rpos + "Response".len()..];
    let code: u32 = {
        // gdbus monitor prints typed values: `uint32 0`. Reading the
        // first digits naively would parse the "32" of "uint32"!
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        let mut parsed = None;
        for (i, tok) in tokens.iter().enumerate() {
            if *tok == "uint32" {
                if let Some(next) = tokens.get(i + 1) {
                    parsed = next.trim_matches(|c| c == ',' || c == '(' || c == ')').parse().ok();
                }
                break;
            }
        }
        // Fallback: first bare-number token.
        parsed.or_else(|| {
            tokens.iter().find_map(|t| {
                let t = t.trim_matches(|c| c == ',' || c == '(' || c == ')');
                if !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()) {
                    t.parse().ok()
                } else {
                    None
                }
            })
        })?
    };
    if code != 0 {
        return Some(PickOutcome::Cancelled);
    }
    let uri_start = segment.find("file://")?;
    let uri_slice = &segment[uri_start..];
    let end = uri_slice
        .find(|c: char| c == '\'' || c == '"' || c == ']' || c.is_whitespace())
        .unwrap_or(uri_slice.len());
    let path = uri_to_path(&uri_slice[..end])?;
    Some(PickOutcome::Selected(path))
}

/// `file:///home/u/My%20Proj/` -> `/home/u/My Proj` (percent-decoded).
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = if let Some(stripped) = rest.strip_prefix("localhost") {
        stripped
    } else {
        rest
    };
    let bytes = path_part.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8_lossy(&out).into_owned();
    // Normalize runs of leading slashes (file://///x from some emitters).
    let s = format!("/{}", s.trim_start_matches('/'));
    let s = s.trim_end_matches('/').to_string();
    Some(PathBuf::from(if s.is_empty() { "/".to_string() } else { s }))
}

fn run_kdialog(initial: &Path, title: &str, directory: bool) -> PickOutcome {
    let mut cmd = Command::new("kdialog");
    cmd.arg("--title").arg(title);
    if directory {
        cmd.arg("--getexistingdirectory").arg(initial);
    } else {
        cmd.arg("--getopenfilename")
            .arg(initial)
            .arg("Application bundles (*.apapplication *.apdrv)");
    }
    finish_simple(cmd, directory)
}

fn run_zenity_like(program: &str, initial: &Path, title: &str, directory: bool) -> PickOutcome {
    let mut cmd = Command::new(program);
    cmd.arg("--file-selection").arg(format!("--title={title}"));
    if directory {
        cmd.arg("--directory");
    }
    cmd.arg(format!("--filename={}", initial.display()));
    if !directory {
        cmd.arg("--file-filter=*.apapplication").arg("--file-filter=*.apdrv");
    }
    finish_simple(cmd, directory)
}

fn run_simple(program: &str, args: &[String], directory: bool) -> PickOutcome {
    let mut cmd = Command::new(program);
    cmd.args(args);
    finish_simple(cmd, directory)
}

fn finish_simple(mut cmd: Command, _directory: bool) -> PickOutcome {
    match cmd.stdout(Stdio::piped()).stderr(Stdio::null()).output() {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if text.is_empty() {
                PickOutcome::Cancelled
            } else {
                PickOutcome::Selected(PathBuf::from(text.lines().next().unwrap_or("").trim()))
            }
        }
        Ok(_) => PickOutcome::Cancelled,
        Err(e) => PickOutcome::Unavailable(format!("spawn dialog: {e}")),
    }
}

// ── Built-in egui browser (fallback when no native dialog exists) ────

#[derive(Debug, Clone)]
pub struct BrowserState {
    pub dir: PathBuf,
    pub filter: String,
    pub mode: BrowserMode,
    /// Dotfiles (.config, .DirIcon, ...) hidden until toggled — the
    /// AppDir-root screenshot was full of untoggleable clutter.
    pub show_hidden: bool,
}

#[derive(Debug, Clone)]
pub struct BrowserEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

impl BrowserState {
    pub fn new(dir: PathBuf, mode: BrowserMode) -> Self {
        let dir = if dir.is_dir() { dir } else { home_dir() };
        Self { dir, filter: String::new(), mode, show_hidden: false }
    }

    /// Real directory listing: directories first, then name-sorted,
    /// filtered by substring when a filter is typed. Includes files —
    /// the caller decides what clicking one means per mode.
    pub fn entries(&self) -> Vec<BrowserEntry> {
        let needle = self.filter.trim().to_lowercase();
        let Ok(read) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out: Vec<BrowserEntry> = read
            .flatten()
            .filter_map(|e| {
                let name = e.path().file_name()?.to_string_lossy().into_owned();
                if !self.show_hidden && name.starts_with('.') {
                    return None;
                }
                if !needle.is_empty() && !name.to_lowercase().contains(&needle) {
                    return None;
                }
                // path().is_dir() follows symlinks: a symlinked folder
                // browses as a folder (file_type() would call it a file).
                let is_dir = e.path().is_dir();
                let size = if is_dir { None } else { e.metadata().ok().map(|m| m.len()) };
                Some(BrowserEntry { path: e.path(), name, is_dir, size })
            })
            .collect();
        out.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }

    pub fn parent(&self) -> Option<PathBuf> {
        self.dir.parent().map(|p| p.to_path_buf())
    }
}

pub fn format_size(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub type PickReceiver = Receiver<PickOutcome>;

/// Spawn a picker thread. The returned receiver yields exactly one
/// outcome; poll it from the egui loop (`try_recv`) each frame.
pub fn spawn_picker(initial: PathBuf, title: &'static str, directory: bool) -> PickReceiver {
    let (tx, rx) = channel::<PickOutcome>();
    std::thread::spawn(move || {
        let outcome = if directory {
            pick_folder(&initial, title)
        } else {
            pick_file(&initial, title)
        };
        let _ = tx.send(outcome);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_selection_order() {
        let none = |_: &str| false;
        assert_eq!(choose_backend(true, &|n| n == "python3"), Some(Backend::Portal));
        assert_eq!(choose_backend(false, &|n| n == "kdialog"), Some(Backend::Kdialog));
        assert_eq!(choose_backend(true, &|n| n == "zenity"), Some(Backend::Zenity));
        assert_eq!(choose_backend(false, &none), None);
        // Portal without its python3 client must not be chosen.
        assert_eq!(choose_backend(true, &|n| n == "kdialog"), Some(Backend::Kdialog));
    }

    #[test]
    fn parses_handle_and_response() {
        let reply = "(objectpath '/org/freedesktop/portal/desktop/request/1_42/abc123',)";
        let h = parse_request_handle(reply).unwrap();
        assert_eq!(h, "/org/freedesktop/portal/desktop/request/1_42/abc123");
        let monitor = format!(
            "{h}: org.freedesktop.portal.Request.Response(\n  uint32 0,\n  {{'uris': <['file:///home/u/My%20Proj/']>}}\n)\n"
        );
        assert_eq!(
            parse_portal_response(&monitor, &h),
            Some(PickOutcome::Selected(PathBuf::from("/home/u/My Proj")))
        );
        let cancelled = format!("{h}: org.freedesktop.portal.Request.Response(uint32 1, {{}})");
        assert_eq!(parse_portal_response(&cancelled, &h), Some(PickOutcome::Cancelled));
        // Another request's response must not match our handle.
        assert_eq!(parse_portal_response(&cancelled, "/org/freedesktop/portal/request/9_9/zz"), None);
    }

    #[test]
    fn uri_decoding() {
        assert_eq!(uri_to_path("file:///home/u/a%20b/"), Some(PathBuf::from("/home/u/a b")));
        assert_eq!(uri_to_path("file://localhost/etc/hosts"), Some(PathBuf::from("/etc/hosts")));
        assert_eq!(uri_to_path("https://x/y"), None);
        assert_eq!(uri_to_path("file:///"), Some(PathBuf::from("/")));
        assert_eq!(uri_to_path("file://///home/u/x/"), Some(PathBuf::from("/home/u/x")));
    }

    #[test]
    fn browser_lists_dirs_first_and_filters() {
        let dir = std::env::temp_dir().join(format!("purple-studio-browser-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zeta")).unwrap();
        std::fs::create_dir_all(dir.join("alpha")).unwrap();
        std::fs::write(dir.join("mid.txt"), "x").unwrap();
        std::fs::write(dir.join("apple.rs"), "yy").unwrap();
        std::fs::write(dir.join(".hidden.txt"), "h").unwrap();
        let mut b = BrowserState::new(dir.clone(), BrowserMode::Folder);
        let names: Vec<String> = b.entries().iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, vec!["alpha", "zeta", "apple.rs", "mid.txt"], "dirs first, then alpha");
        b.filter = "app".into();
        let names: Vec<String> = b.entries().iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, vec!["apple.rs"]);
        assert_eq!(b.parent(), Some(std::env::temp_dir()));
        // Dotfiles hidden by default (the .hidden.txt above must be
        // filtered even with an empty filter), shown on toggle.
        b.filter.clear();
        let names: Vec<String> = b.entries().iter().map(|e| e.name.clone()).collect();
        assert!(!names.iter().any(|n| n == ".hidden.txt"), "hidden by default: {names:?}");
        b.show_hidden = true;
        let names: Vec<String> = b.entries().iter().map(|e| e.name.clone()).collect();
        assert!(names.iter().any(|n| n == ".hidden.txt"), "shown when toggled: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
