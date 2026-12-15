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
