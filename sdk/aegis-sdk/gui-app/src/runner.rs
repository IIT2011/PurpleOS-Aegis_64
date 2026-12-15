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
use std::thread;

pub enum UiEvent {
    Line(String),
    SerialLine(String),
    AiLine(String),
    AiDone(String),
    FsChanged(Vec<std::path::PathBuf>),
    FsDeleted(Vec<std::path::PathBuf>),
}

/// Locate the `aegis` binary: $AEGIS_BIN, else walk up from this exe
/// looking for a sibling `aegis` in a `target/debug` dir, else PATH.
pub fn find_aegis(sdk_root: &std::path::Path) -> PathBuf {
    if let Ok(p) = std::env::var("AEGIS_BIN") {
        return PathBuf::from(p);
    }
    let exe_name = if cfg!(windows) { "aegis.exe" } else { "aegis" };
    // Sibling of this executable (dist/ layout on Windows, target/debug on Linux).
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(exe_name);
            if sibling.exists() {
                return sibling;
            }
        }
    }
    // Known build locations relative to the SDK root (no absolute paths).
    // Depth-agnostic: the SDK may sit at <home>/SDK (repo target two levels
    // up via the home dir) or inside the repo tree; bind-mount alias paths
    // (e.g. /data/data/... vs /root/termux) shift depths, so probe several.
    let mut candidates = Vec::new();
    for depth in 1..=3usize {
        let mut base = sdk_root.to_path_buf();
        for _ in 0..depth {
            base.push("..");
        }
        for profile in ["debug", "release"] {
            candidates.push(base.join("Aegis_Purple-Applications/target").join(profile).join(exe_name));
        }
    }
    candidates.push(sdk_root.join("gui-app/dist").join(exe_name));
    candidates.push(sdk_root.join("gui-app/target/debug").join(exe_name));
    candidates.push(sdk_root.join("tools/aegis/target/debug").join(exe_name));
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
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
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
}

pub fn find_ovmf() -> Option<(PathBuf, PathBuf)> {
    if let (Ok(code), Ok(vars)) = (std::env::var("AEGIS_OVMF_CODE"), std::env::var("AEGIS_OVMF_VARS")) {
        let (c, v) = (PathBuf::from(code), PathBuf::from(vars));
        if c.exists() && v.exists() {
            return Some((c, v));
        }
    }
    let candidates = [
        ("/usr/share/OVMF/OVMF_CODE.fd", "/usr/share/OVMF/OVMF_VARS.fd"),
        ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
        ("/usr/share/OVMF/x64/OVMF_CODE.fd", "/usr/share/OVMF/x64/OVMF_VARS.fd"),
        ("/usr/share/OVMF/x64/OVMF_CODE_4M.fd", "/usr/share/OVMF/x64/OVMF_VARS_4M.fd"),
        ("/usr/share/edk2/x64/OVMF_CODE.fd", "/usr/share/edk2/x64/OVMF_VARS.fd"),
        ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
    ];
    candidates.iter().find_map(|(c, v)| {
        if PathBuf::from(c).exists() && PathBuf::from(v).exists() {
            Some((PathBuf::from(c), PathBuf::from(v)))
        } else {
            None
        }
    })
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
    let vars_copy = std::env::temp_dir().join("purple-studio-ovmf-vars.fd");
    std::fs::copy(&vars_src, &vars_copy).map_err(|e| format!("copy OVMF vars: {e}"))?;
    let serial_port: u16 = free_port();
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-machine", "q35", "-m", memory])
        .args(["-drive", &format!("if=pflash,unit=0,format=raw,readonly=on,file={}", code_fw.display())])
        .args(["-drive", &format!("if=pflash,unit=1,format=raw,file={}", vars_copy.display())])
        .args(["-drive", &format!("file={},format=raw,index=0,media=disk", image.display())])
        .args(["-chardev", &format!("socket,host=127.0.0.1,port={},server=on,wait=off,id=ser", serial_port)])
        .args(["-serial", "chardev:ser"])
        .args(["-display", display, "-no-reboot"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn qemu-system-x86_64: {e}"))?;
    // Drain QEMU's own stdout/stderr into the output pane too.
    if let Some(out) = child.stdout.take() {
        let tx2 = tx.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(out);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let _ = tx2.send(UiEvent::Line(format!("[qemu] {}", line.trim_end())));
                    }
                }
            }
        });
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
    Ok(QemuSession { child, serial_tx: Some(serial_tx), serial_port })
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
}

// ── Project file watcher ─────────────────────────────────────────────
// Polls the project tree (skipping build dirs) and reports created /
// modified / deleted paths so the IDE can live-reload files that an
// external agent (e.g. OpenCode) is actively editing.

pub type WatchSnapshot = std::collections::BTreeMap<std::path::PathBuf, (u64, u64)>;

pub fn snapshot_tree(root: &std::path::Path) -> WatchSnapshot {
    fn walk(dir: &std::path::Path, depth: usize, out: &mut WatchSnapshot) {
        if depth > 8 {
            return;
        }
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for entry in read.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if matches!(name.as_ref(), "target" | ".git" | "out" | "node_modules") {
                continue;
            }
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                walk(&path, depth + 1, out);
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
