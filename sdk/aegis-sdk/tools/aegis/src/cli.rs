//! Shared CLI plumbing: argument parsing, exit codes, output modes.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// Structured exit codes (documented in `aegis --help`).
pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILURE: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_UNSUPPORTED: i32 = 3;
pub const EXIT_ENVIRONMENT: i32 = 4;

#[derive(Clone, Debug)]
pub struct Args {
    pub flags: BTreeMap<String, String>,
    pub positionals: Vec<String>,
    pub json: bool,
    pub dry_run: bool,
}

impl Args {
    /// Parse args after the command name. `--json` and `--dry-run` are
    /// extracted globally; other `--flag value` pairs land in `flags`,
    /// bare `--flag` becomes `"true"`.
    pub fn parse(args: &[String]) -> Self {
        let mut flags = BTreeMap::new();
        let mut positionals = Vec::new();
        let mut json = false;
        let mut dry_run = false;
        let mut rest: Vec<&String> = args.iter().collect();
        while let Some(arg) = rest.first().copied() {
            rest.remove(0);
            match arg.as_str() {
                "--json" => json = true,
                "--dry-run" => dry_run = true,
                "--help" | "-h" => {
                    flags.insert("help".to_string(), "true".to_string());
                }
                _ => {
                    if let Some(flag) = arg.strip_prefix("--") {
                        if let Some(next) = rest.first() {
                            if !next.starts_with("--") {
                                flags.insert(flag.to_string(), next.to_string());
                                rest.remove(0);
                                continue;
                            }
                        }
                        flags.insert(flag.to_string(), "true".to_string());
                    } else {
                        positionals.push(arg.clone());
                    }
                }
            }
        }
        Self {
            flags,
            positionals,
            json,
            dry_run,
        }
    }

    pub fn get(&self, flag: &str) -> Option<&str> {
        self.flags.get(flag).map(|s| s.as_str())
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.contains_key(flag)
    }

    pub fn require(&self, flag: &str) -> Result<String, String> {
        self.get(flag)
            .map(|s| s.to_string())
            .ok_or_else(|| format!("missing required --{flag}"))
    }

    pub fn positional(&self, index: usize) -> Option<&str> {
        self.positionals.get(index).map(|s| s.as_str())
    }
}

#[derive(Debug)]
pub struct CliError {
    pub message: String,
    pub code: i32,
}

impl CliError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: EXIT_FAILURE,
        }
    }
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: EXIT_USAGE,
        }
    }
    pub fn environment(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: EXIT_ENVIRONMENT,
        }
    }
}

impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

pub type CliResult<T> = Result<T, CliError>;

/// Locate the SDK root: $AEGIS_SDK_ROOT, else walk up from cwd, else walk
/// up from the executable — looking for `libraries/apapplication`.
pub fn sdk_root() -> Option<PathBuf> {
    if let Ok(root) = std::env::var("AEGIS_SDK_ROOT") {
        let path = PathBuf::from(root);
        if is_sdk_root(&path) {
            return Some(path);
        }
    }
    let mut cwd = std::env::current_dir().ok()?;
    loop {
        if is_sdk_root(&cwd) {
            return Some(cwd);
        }
        if !cwd.pop() {
            break;
        }
    }
    let mut exe = std::env::current_exe().ok()?;
    loop {
        if !exe.pop() {
            break;
        }
        if is_sdk_root(&exe) {
            return Some(exe);
        }
    }
    None
}

pub fn is_sdk_root(path: &std::path::Path) -> bool {
    path.join("libraries/apapplication/Cargo.toml").exists()
        && path.join("build/common/purple_gui.ld").exists()
}

/// Templates live at `<root>/templates` in the relocated SDK layout
/// (`sdk/aegis-sdk/`) and at `<root>/SDK/templates` in the old monorepo
/// layout. Accept both so one binary works in either home (including
/// inside the Purple Studio AppImage, whose root mirrors the new layout).
pub fn templates_dir(root: &std::path::Path) -> PathBuf {
    let direct = root.join("templates");
    if direct.is_dir() {
        direct
    } else {
        root.join("SDK/templates")
    }
}

/// `sdkcmds.dtbase` likewise sits at the root in the new layout and under
/// `SDK/` in the old one.
pub fn dtbase_path(root: &std::path::Path) -> PathBuf {
    let direct = root.join("sdkcmds.dtbase");
    if direct.exists() {
        direct
    } else {
        root.join("SDK/sdkcmds.dtbase")
    }
}

/// Locate the dev OS kernel copy (`devos/` with its own Cargo.toml).
///
/// Search order: `$AEGIS_DEVOS_DIR`, `$PURPLE_STUDIO_SDK_ROOT`, the SDK
/// root itself (`<root>/devos`, old `<root>/SDK/devos`), ancestors of
/// the root and of the cwd, then common checkout locations under
/// `$HOME` (`Projects/*/sdk/aegis-sdk/devos`, `*/sdk/aegis-sdk/devos`).
/// This is what lets `aegis compile` work from inside the Purple
/// Studio AppImage, whose mount root has no `devos/` of its own in
/// older builds and is read-only in all builds.
pub fn find_devos_source(root: &std::path::Path) -> Option<PathBuf> {
    fn valid(p: &PathBuf) -> bool {
        p.join("Cargo.toml").exists()
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::env::var("AEGIS_DEVOS_DIR") {
        if !d.is_empty() {
            candidates.push(PathBuf::from(d));
        }
    }
    if let Ok(r) = std::env::var("PURPLE_STUDIO_SDK_ROOT") {
        if !r.is_empty() {
            candidates.push(PathBuf::from(&r).join("devos"));
            candidates.push(PathBuf::from(&r).join("SDK/devos"));
        }
    }
    candidates.push(root.join("devos"));
    candidates.push(root.join("SDK/devos"));
    for anc in root.ancestors().skip(1).take(4) {
        candidates.push(anc.join("devos"));
        candidates.push(anc.join("sdk/aegis-sdk/devos"));
        candidates.push(anc.join("SDK/devos"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors().take(4) {
            candidates.push(anc.join("sdk/aegis-sdk/devos"));
            candidates.push(anc.join("devos"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        let projects = home.join("Projects");
        if let Ok(read) = std::fs::read_dir(&projects) {
            for entry in read.flatten() {
                candidates.push(entry.path().join("sdk/aegis-sdk/devos"));
            }
        }
        if let Ok(read) = std::fs::read_dir(&home) {
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                candidates.push(entry.path().join("sdk/aegis-sdk/devos"));
            }
        }
    }
    candidates.into_iter().find(|p| valid(p))
}

/// Writable working-copy location for a read-only devos source
/// (AppImage squashfs mount): `$XDG_CACHE_HOME/purple-studio/devos`,
/// else `~/.cache/purple-studio/devos`, else the temp dir.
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

pub fn dir_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(format!(".aegis-write-probe-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Recursive copy for the read-only devos case: skips build-output
/// dirs (`target/`, `.git/`) and generated disk images (`*.img`,
/// regenerated by compile).
pub fn copy_tree_skip(src: &std::path::Path, dst: &std::path::Path) -> CliResult<()> {
    std::fs::create_dir_all(dst).map_err(|e| CliError::new(e.to_string()))?;
    for entry in std::fs::read_dir(src).map_err(|e| CliError::new(e.to_string()))? {
        let entry = entry.map_err(|e| CliError::new(e.to_string()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let from = entry.path();
        let ft = entry.file_type().map_err(|e| CliError::new(e.to_string()))?;
        if ft.is_dir() {
            if name == "target" || name == ".git" {
                continue;
            }
            copy_tree_skip(&from, &dst.join(&name))?;
        } else {
            if from.extension().is_some_and(|x| x == "img") {
                continue;
            }
            let to = dst.join(&name);
            std::fs::copy(&from, &to).map_err(|e| CliError::new(e.to_string()))?;
            // The copy must be writable even when the source is a
            // read-only mount (fs::copy preserves source permissions).
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(&from) {
                    let mode = meta.permissions().mode() | 0o200;
                    let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(mode));
                }
            }
        }
    }
    Ok(())
}

/// Content stamp of a devos source tree (sorted relpaths + bytes,
/// skipping target/.git/*.img — same exclusions as the copy). Used to
/// reuse the writable cache copy when the source is unchanged, so
/// repeat compiles are incremental instead of full recopy+rebuild.
pub fn source_stamp(src: &std::path::Path) -> String {
    use sha2::{Digest, Sha256};
    fn walk(dir: &std::path::Path, base: &std::path::Path, acc: &mut Vec<(String, PathBuf)>) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if name == "target" || name == ".git" {
                    continue;
                }
                walk(&path, base, acc);
            } else {
                if path.extension().is_some_and(|x| x == "img") {
                    continue;
                }
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                acc.push((rel, path));
            }
        }
    }
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    walk(src, src, &mut files);
    files.sort();
    let mut hasher = Sha256::new();
    for (rel, path) in &files {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        if let Ok(bytes) = std::fs::read(path) {
            hasher.update(&bytes);
        }
        hasher.update(b"\0");
    }
    hex(&hasher.finalize())
}

/// Resolve a *writable* devos copy for `aegis compile`: the source in
/// place when writable (normal checkout), else a fresh copy in the
/// cache dir (AppImage mount is read-only squashfs — compile writes
/// devapps/, generated registry, keys, target/ and build/ outputs).
/// Unchanged sources reuse the cache copy (stamp-matched).
pub fn ensure_writable_devos(root: &std::path::Path) -> CliResult<PathBuf> {
    let source = find_devos_source(root).ok_or_else(|| {
        CliError::environment(format!(
            "dev OS copy (devos/) not found: searched {}, $AEGIS_DEVOS_DIR, \
             $PURPLE_STUDIO_SDK_ROOT, ancestors and ~/Projects/*/sdk/aegis-sdk/devos. \
             Clone PurpleOS-Aegis_64 (devos lives at sdk/aegis-sdk/devos) or set \
             PURPLE_STUDIO_SDK_ROOT=<that sdk/aegis-sdk dir>",
            root.join("devos").display()
        ))
    })?;
    if dir_writable(&source) {
        return Ok(source);
    }
    let dest = devos_cache_dir();
    let stamp = source_stamp(&source);
    let stamp_path = dest.join(".aegis-source-stamp");
    if dest.join("Cargo.toml").exists() {
        if let Ok(existing) = std::fs::read_to_string(&stamp_path) {
            if existing.trim() == stamp {
                println!(
                    "reusing dev OS working copy at {} (source unchanged)",
                    dest.display()
                );
                return Ok(dest);
            }
        }
    }
    println!(
        "dev OS copy at {} is read-only — copying to writable cache {} …",
        source.display(),
        dest.display()
    );
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| CliError::new(e.to_string()))?;
    }
    copy_tree_skip(&source, &dest)?;
    let _ = std::fs::write(&stamp_path, format!("{stamp}\n"));
    println!("dev OS working copy ready at {}", dest.display());
    Ok(dest)
}

/// Kernel checkout root (for the canonical packer), from $PURPLE_OS_ROOT.
pub fn kernel_root() -> Option<PathBuf> {
    let root = std::env::var("PURPLE_OS_ROOT").ok()?;
    let path = PathBuf::from(root);
    if path.join("scripts/package_gui_app.py").exists() {
        Some(path)
    } else {
        None
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex(&hasher.finalize())
}

/// Print a line, or a JSON object when `--json` was requested by caller
/// (callers build the object; this only centralizes the human path).
pub fn out(json: bool, human: &str, json_value: &str) {
    if json {
        println!("{json_value}");
    } else {
        print!("{human}");
        if !human.ends_with('\n') {
            println!();
        }
    }
}

pub fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("aegis-cli-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copy_tree_skips_target_and_images() {
        let src = tempdir("copy-src");
        let dst = tempdir("copy-dst").join("devos");
        std::fs::write(src.join("Cargo.toml"), "[package]").unwrap();
        std::fs::create_dir_all(src.join("src")).unwrap();
        std::fs::write(src.join("src/lib.rs"), "x").unwrap();
        std::fs::create_dir_all(src.join("target/debug")).unwrap();
        std::fs::write(src.join("target/debug/blob"), "junk").unwrap();
        std::fs::create_dir_all(src.join("build")).unwrap();
        std::fs::write(src.join("build/dev-uefi.img"), "huge").unwrap();
        std::fs::write(src.join("build/mkaegisfs_disk"), "tool").unwrap();
        copy_tree_skip(&src, &dst).unwrap();
        assert!(dst.join("Cargo.toml").exists());
        assert!(dst.join("src/lib.rs").exists());
        assert!(dst.join("build/mkaegisfs_disk").exists(), "build tools kept");
        #[cfg(unix)]
        {
            // Read-only source files must land writable in the copy.
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(src.join("src/lib.rs"), std::fs::Permissions::from_mode(0o444)).unwrap();
            let dst2 = tempdir("copy-ro").join("devos");
            copy_tree_skip(&src, &dst2).unwrap();
            let mode = std::fs::metadata(dst2.join("src/lib.rs")).unwrap().permissions().mode();
            assert_ne!(mode & 0o200, 0, "copied file must be owner-writable");
            std::fs::write(dst2.join("src/lib.rs"), "y").unwrap();
            let _ = std::fs::remove_dir_all(dst2.parent().unwrap());
        }
        assert!(!dst.join("target").exists(), "target/ skipped");
        assert!(!dst.join("build/dev-uefi.img").exists(), "images skipped (regenerated)");
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(dst.parent().unwrap());
    }

    #[test]
    fn dir_writable_probe() {
        let d = tempdir("writable");
        assert!(dir_writable(&d));
        // Probe file must not linger.
        assert!(!d.join(format!(".aegis-write-probe-{}", std::process::id())).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o500)).unwrap();
            assert!(!dir_writable(&d), "read-only dir must probe unwritable");
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn source_stamp_detects_content_changes_only() {
        let src = tempdir("stamp-src");
        std::fs::write(src.join("Cargo.toml"), "[package]").unwrap();
        std::fs::create_dir_all(src.join("target")).unwrap();
        std::fs::write(src.join("target/junk"), "x").unwrap();
        let s1 = source_stamp(&src);
        std::fs::write(src.join("target/junk"), "changed").unwrap();
        assert_eq!(source_stamp(&src), s1, "target/ changes must not affect the stamp");
        std::fs::write(src.join("src.txt"), "hello").unwrap();
        assert_ne!(source_stamp(&src), s1, "source change must change the stamp");
        let _ = std::fs::remove_dir_all(&src);
    }

    #[test]
    fn find_devos_prefers_direct_child() {
        let root = tempdir("devos-find");
        std::fs::create_dir_all(root.join("devos")).unwrap();
        std::fs::write(root.join("devos/Cargo.toml"), "[package]").unwrap();
        // env overrides cleared for determinism in this process's other tests is
        // unnecessary: direct child is checked before HOME globs, and
        // AEGIS_DEVOS_DIR/PURPLE_STUDIO_SDK_ROOT are unset in the test env.
        assert_eq!(find_devos_source(&root), Some(root.join("devos")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
