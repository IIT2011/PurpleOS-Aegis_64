//! Minimal `sdkcmds.dtbase` reader (same record format as the kernel
//! `cmd.dtbase`): header `#` lines with SHA-256 checksum, then
//! `[cmd:name]` blocks with cat/target/desc/usage. Used by the GUI to
//! list/register every SDK command without invoking `aegis list`.

use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct CmdRecord {
    pub name: String,
    pub category: String,
    pub target: String,
    pub desc: String,
    pub usage: String,
}

pub struct Database {
    pub records: Vec<CmdRecord>,
    pub checksum_ok: bool,
    pub path: std::path::PathBuf,
}

pub fn load(path: &std::path::Path) -> Result<Database, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    parse(&text).map(|mut db| {
        db.path = path.to_path_buf();
        db
    })
}

pub fn parse(text: &str) -> Result<Database, String> {
    let mut declared_sum: Option<String> = None;
    let mut body_start = text.len();
    let mut offset = 0usize;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# CHECKSUM:") {
            declared_sum = Some(rest.trim().to_string());
        }
        if line.starts_with("[cmd:") {
            body_start = offset;
            break;
        }
        offset += line.len() + 1;
    }
    let body = &text[body_start..];
    let checksum_ok = match &declared_sum {
        Some(expected) => {
            let mut hasher = Sha256::new();
            hasher.update(body.as_bytes());
            let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
            actual == *expected
        }
        None => false,
    };
    let mut records = Vec::new();
    let mut current: Option<CmdRecord> = None;
    for line in body.lines() {
        if let Some(name) = line.strip_prefix("[cmd:").and_then(|s| s.strip_suffix(']')) {
            if let Some(r) = current.take() {
                records.push(r);
            }
            current = Some(CmdRecord {
                name: name.to_string(),
                category: String::new(),
                target: String::new(),
                desc: String::new(),
                usage: String::new(),
            });
        } else if let Some(r) = current.as_mut() {
            if let Some(v) = line.strip_prefix("cat=") {
                r.category = v.to_string();
            } else if let Some(v) = line.strip_prefix("target=") {
                r.target = v.to_string();
            } else if let Some(v) = line.strip_prefix("desc=") {
                r.desc = v.to_string();
            } else if let Some(v) = line.strip_prefix("usage=") {
                r.usage = v.to_string();
            }
        }
    }
    if let Some(r) = current.take() {
        records.push(r);
    }
    if records.is_empty() {
        return Err("no command records parsed".into());
    }
    Ok(Database { records, checksum_ok, path: Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records_and_checksum() {
        let payload = "[cmd:doctor]\ncat=Diag\ntarget=aegis:doctor\ndesc=Diagnose env\nusage=aegis doctor\n\n";
        let mut hasher = Sha256::new();
        hasher.update(payload.as_bytes());
        let sum: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let text = format!("# AEGIS64 SDK COMMAND DATABASE\n# CHECKSUM: {sum}\n# COMMAND COUNT: 1\n\n{payload}");
        let db = parse(&text).unwrap();
        assert!(db.checksum_ok);
        assert_eq!(db.records.len(), 1);
        assert_eq!(db.records[0].name, "doctor");
        assert_eq!(db.records[0].category, "Diag");
    }
}
