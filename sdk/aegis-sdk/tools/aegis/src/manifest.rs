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

pub fn load(path: &Path) -> Result<AppToml, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
}

pub fn parse_caps(value: &toml::Value) -> Result<u32, String> {
    match value {
        toml::Value::Integer(n) if *n >= 0 => Ok(*n as u32),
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
    pub fn binary_name(&self) -> String {
        self.binary
            .clone()
            .unwrap_or_else(|| self.id.replace('.', "-"))
    }
}
