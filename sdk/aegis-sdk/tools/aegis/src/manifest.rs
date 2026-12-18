//! `app.toml` (source-side manifest) parsing shared by check/new/package.

use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Deserialize)]
pub struct AppToml {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_caps")]
    pub capabilities: toml::Value,
    #[serde(default = "default_priority")]
    pub priority: u32,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub stack: u32,
    /// Binary (ELF) name produced by the app's Cargo build, when it differs
    /// from the package name (e.g. terminal package → `terminal` binary).
    #[serde(default)]
    pub binary: Option<String>,
}

fn default_caps() -> toml::Value {
    toml::Value::Integer(0)
}

fn default_priority() -> u32 {
    2
}

/// Default stack size for apps that omit `stack` in app.toml. Shared by
/// the compile (dev OS) and package (canonical packer) paths so an unset
/// value means the same thing everywhere.
pub const DEFAULT_STACK: u32 = 262144;

/// Canonical app id rule (same as `aegis check` and the kernel/bundle
/// parser): lowercase alphanumeric segments separated by single dots,
/// bounded by the AegisFS path limit.
pub fn validate_id(id: &str) -> Result<(), String> {
    if !apapplication::valid_id(id) {
        return Err(format!(
            "id {id:?} is not a canonical app id (lowercase segments, single dots)"
        ));
    }
    if id.len() > 21 {
        return Err(format!("id {id:?} exceeds 21 bytes (AegisFS path limit)"));
    }
    Ok(())
}

/// Truncate a text field on a char boundary to fit a fixed-size bundle
/// field (the canonical packer does the same instead of failing).
pub fn truncate_field(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

pub fn load(path: &Path) -> Result<AppToml, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
}

pub fn parse_caps(value: &toml::Value) -> Result<u32, String> {
    match value {
        toml::Value::Integer(n) if *n >= 0 => {
            u32::try_from(*n).map_err(|_| format!("capability value {n} exceeds u32"))
        }
        toml::Value::String(s) => parse_caps_str(s),
        toml::Value::Integer(_) => Err("capabilities must not be negative".into()),
        _ => Ok(0),
    }
}

pub fn parse_caps_str(value: &str) -> Result<u32, String> {
    let trimmed = value.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).map_err(|_| format!("invalid capability hex: {value}"))
    } else {
        trimmed
            .parse::<u32>()
            .map_err(|_| format!("invalid capability value: {value}"))
    }
}

impl AppToml {
    pub fn caps(&self) -> Result<u32, String> {
        parse_caps(&self.capabilities)
    }
    /// Stack size to pass to the APEXEC converter/packer: the manifest
    /// value, or the shared default when unset (0).
    pub fn stack_or_default(&self) -> u32 {
        if self.stack == 0 {
            DEFAULT_STACK
        } else {
            self.stack
        }
    }
    /// Binary (ELF) file name. Rejects anything that is not a plain file
    /// name so a manifest cannot steer lookups outside the target dir.
    pub fn binary_name(&self) -> Result<String, String> {
        let name = self
            .binary
            .clone()
            .unwrap_or_else(|| self.id.replace('.', "-"));
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return Err(format!(
                "binary name {name:?} must be a plain file name (no path separators)"
            ));
        }
        Ok(name)
    }
}
