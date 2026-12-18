//! SDK command registry — single source of truth for `aegis` commands.
//!
//! Mirrors the Purple OS kernel command database (`cmd.dtbase`, generated
//! by `scripts/generate_cmd_dtbase.py` there): one `[cmd:name]` record per
//! command with `cat=`, `target=`, `desc=`, `usage=` fields, under a
//! header carrying a checksum and command count. The SDK file
//! (`SDK/sdkcmds.dtbase`) uses a SHA-256 *checksum* header — it is a
//! developer-tool database, **not** Creator-RSA-signed like the on-target
//! `cmd.dtbase`, and it never claims otherwise.
//!
//! Field limits mirror the kernel parser: name ≤24, category ≤16,
//! target ≤24, desc ≤64, usage ≤48 bytes (enforced in tests).

use crate::cli::sha256_hex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdEntry {
    pub name: &'static str,
    pub category: &'static str,
    pub target: &'static str,
    pub desc: &'static str,
    pub usage: &'static str,
}

/// The full `aegis` command surface, including aliases and multi-word
/// subcommands (mirroring how `cmd.dtbase` registers e.g. "verify security"
/// as one name). Every dispatchable command must appear here — a test
/// enforces parity with `main.rs` dispatch.
pub const COMMANDS: &[CmdEntry] = &[
    // Diagnostics
    CmdEntry {
        name: "doctor",
        category: "Diag",
        target: "aegis:doctor",
        desc: "Diagnose toolchain and SDK environment",
        usage: "aegis doctor [--json]",
    },
    CmdEntry {
        name: "info",
        category: "Diag",
        target: "aegis:info",
        desc: "Print SDK, target, ABI and format facts",
        usage: "aegis info [--json]",
    },
    // CLI meta
    CmdEntry {
        name: "help",
        category: "CLI",
        target: "aegis:help",
        desc: "Show help for a command or topic",
        usage: "aegis help [command]",
    },
    CmdEntry {
        name: "version",
        category: "CLI",
        target: "aegis:version",
        desc: "Print aegis version",
        usage: "aegis version",
    },
    CmdEntry {
        name: "ver",
        category: "CLI",
        target: "aegis:version",
        desc: "Print aegis version (alias)",
        usage: "aegis ver",
    },
    CmdEntry {
        name: "list",
        category: "CLI",
        target: "aegis:list",
        desc: "List all SDK commands from sdkcmds.dtbase",
        usage: "aegis list [--category C]",
    },
    CmdEntry {
        name: "search",
        category: "CLI",
        target: "aegis:search",
        desc: "Search SDK commands by keyword",
        usage: "aegis search <term>",
    },
    CmdEntry {
        name: "which",
        category: "CLI",
        target: "aegis:which",
        desc: "Locate a command in sdkcmds.dtbase",
        usage: "aegis which <command>",
    },
    CmdEntry {
        name: "completions",
        category: "CLI",
        target: "aegis:completions",
        desc: "Print shell completions (bash|zsh|fish)",
        usage: "aegis completions <shell>",
    },
    CmdEntry {
        name: "cmd",
        category: "CLI",
        target: "aegis:cmd",
        desc: "Manage sdkcmds.dtbase (generate|verify|info)",
        usage: "aegis cmd <generate|verify|info>",
    },
    // App development
    CmdEntry {
        name: "new",
        category: "AppDev",
        target: "aegis:new",
        desc: "Generate a project from an SDK template",
        usage: "aegis new app|driver <name>",
    },
    CmdEntry {
        name: "new app",
        category: "AppDev",
        target: "aegis:new",
        desc: "Generate an application project",
        usage: "aegis new app <name> [--template T]",
    },
    CmdEntry {
        name: "new driver",
        category: "AppDev",
        target: "aegis:new",
        desc: "Generate a driver project (fixture mode)",
        usage: "aegis new driver <name>",
    },
    CmdEntry {
        name: "build",
        category: "AppDev",
        target: "aegis:build",
        desc: "Build a project for x86_64-unknown-none",
        usage: "aegis build [--app DIR] [--features F]",
    },
    CmdEntry {
        name: "check",
        category: "AppDev",
        target: "aegis:check",
        desc: "Validate app.toml manifest and layout",
        usage: "aegis check [DIR]",
    },
    CmdEntry {
        name: "inspect",
        category: "AppDev",
        target: "aegis:inspect",
        desc: "Inspect .apapplication / .apdrv bundles",
        usage: "aegis inspect <file> [--pubkey K]",
    },
    CmdEntry {
        name: "package",
        category: "AppDev",
        target: "aegis:package",
        desc: "Sign and pack a .apapplication bundle",
        usage: "aegis package [--app DIR] ...",
    },
    CmdEntry {
        name: "pkg",
        category: "AppDev",
        target: "aegis:package",
        desc: "Sign and pack a bundle (alias)",
        usage: "aegis pkg [--app DIR] ...",
    },
    CmdEntry {
        name: "test",
        category: "AppDev",
        target: "aegis:test",
        desc: "Host tests plus freestanding build check",
        usage: "aegis test [--app DIR]",
    },
    CmdEntry {
        name: "run",
        category: "AppDev",
        target: "aegis:run",
        desc: "On-target run guidance (blocked on host)",
        usage: "aegis run <bundle>",
    },
    CmdEntry {
        name: "clean",
        category: "AppDev",
        target: "aegis:clean",
        desc: "cargo clean plus remove out/ directory",
        usage: "aegis clean [--app DIR]",
    },
    CmdEntry {
        name: "compile",
        category: "AppDev",
        target: "aegis:compile",
        desc: "Build+embed app into dev OS, rebuild image",
        usage: "aegis compile [--app DIR] [--run] [--features F]",
    },
    // SDK / ZYRIX helpers
    CmdEntry {
        name: "docs",
        category: "SDK",
        target: "aegis:docs",
        desc: "List SDK documentation paths",
        usage: "aegis docs [--open]",
    },
    CmdEntry {
        name: "zyrix",
        category: "SDK",
        target: "aegis:zyrix",
        desc: "ZYRIX developer helpers (validation only)",
        usage: "aegis zyrix <subcommand>",
    },
    CmdEntry {
        name: "zyrix validate",
        category: "SDK",
        target: "aegis:zyrix",
        desc: "Validate the application catalog rules",
        usage: "aegis zyrix validate",
    },
    CmdEntry {
        name: "zyrix catalog",
        category: "SDK",
        target: "aegis:zyrix",
        desc: "Emit a catalog entry from a bundle",
        usage: "aegis zyrix catalog <bundle>",
    },
    CmdEntry {
        name: "zyrix check-manifest",
        category: "SDK",
        target: "aegis:zyrix",
        desc: "Check reserved [zyrix] table syntax",
        usage: "aegis zyrix check-manifest <toml>",
    },
    CmdEntry {
        name: "sdk",
        category: "SDK",
        target: "aegis:sdk",
        desc: "SDK self-management commands",
        usage: "aegis sdk <doctor|info|install|update>",
    },
    CmdEntry {
        name: "sdk doctor",
        category: "SDK",
        target: "aegis:sdk",
        desc: "Diagnose SDK environment (alias)",
        usage: "aegis sdk doctor",
    },
    CmdEntry {
        name: "sdk info",
        category: "SDK",
        target: "aegis:sdk",
        desc: "Print SDK facts (alias)",
        usage: "aegis sdk info",
    },
    CmdEntry {
        name: "sdk install",
        category: "SDK",
        target: "aegis:sdk",
        desc: "Verify SDK layout and setup steps",
        usage: "aegis sdk install [--dry-run]",
    },
    CmdEntry {
        name: "sdk update",
        category: "SDK",
        target: "aegis:sdk",
        desc: "Guidance only; auto-update unsupported",
        usage: "aegis sdk update",
    },
];

/// Render the payload (records only, exactly like `build_payload()` in the
/// kernel generator).
pub fn payload(entries: &[CmdEntry]) -> String {
    let mut out = String::new();
    for e in entries {
        out.push_str(&format!(
            "[cmd:{}]\ncat={}\ntarget={}\ndesc={}\nusage={}\n\n",
            e.name, e.category, e.target, e.desc, e.usage
        ));
    }
    out
}

/// Render the full database file text (header + payload).
pub fn render(entries: &[CmdEntry]) -> String {
    let body = payload(entries);
    let checksum = sha256_hex(body.as_bytes());
    format!(
        "# AEGIS64 SDK COMMAND DATABASE\n\
         # SOURCE: SDK/tools/aegis builtin registry (single source of truth)\n\
         # ALGORITHM: SHA-256 checksum over payload records (SDK-local integrity;\n\
         #            NOT a Creator RSA signature — on-target cmd.dtbase is separate)\n\
         # CHECKSUM: {checksum}\n\
         # COMMAND COUNT: {}\n\
         \n\
         {body}",
        entries.len()
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedEntry {
    pub name: String,
    pub category: String,
    pub target: String,
    pub desc: String,
    pub usage: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedDb {
    pub entries: Vec<ParsedEntry>,
    pub checksum_ok: bool,
    pub declared_count: Option<usize>,
}

/// Parse a database file in the cmd.dtbase record format. Mirrors the
/// kernel text format (header `#` lines, then `[cmd:name]` blocks).
/// Returns Err(message) on structural problems; checksum mismatch is
/// reported via `checksum_ok=false` rather than error so callers can
/// show both facts (same spirit as kernel signature_verified flag).
pub fn parse(text: &str) -> Result<ParsedDb, String> {
    let mut declared_count: Option<usize> = None;
    let mut declared_checksum: Option<String> = None;
    let mut body_start = text.len();
    let mut offset = 0usize;
    // Walk inclusive line chunks so offsets stay exact for CRLF files and
    // for a final line without a newline (line.len() + 1 drifts/can slice
    // past a multibyte header on a non-char boundary).
    for chunk in text.split_inclusive('\n') {
        let line = chunk.trim_end_matches(['\n', '\r']);
        if let Some(rest) = line.strip_prefix("# CHECKSUM:") {
            declared_checksum = Some(rest.trim().to_string());
        }
        if let Some(rest) = line.strip_prefix("# COMMAND COUNT:") {
            declared_count = rest.trim().parse().ok();
        }
        if line.starts_with("[cmd:") {
            body_start = offset;
            break;
        }
        offset += chunk.len();
    }
    let body = &text[body_start..];
    let checksum_ok = match &declared_checksum {
        Some(expected) => sha256_hex(body.as_bytes()) == expected.trim().to_lowercase(),
        None => false,
    };
    let mut entries: Vec<ParsedEntry> = Vec::new();
    let mut current: Option<ParsedEntry> = None;
    let flush = |entries: &mut Vec<ParsedEntry>, current: &mut Option<ParsedEntry>| {
        if let Some(e) = current.take() {
            entries.push(e);
        }
    };
    for line in body.lines() {
        if let Some(name) = line.strip_prefix("[cmd:").and_then(|s| s.strip_suffix(']')) {
            flush(&mut entries, &mut current);
            current = Some(ParsedEntry {
                name: name.to_string(),
                category: String::new(),
                target: String::new(),
                desc: String::new(),
                usage: String::new(),
            });
        } else if let Some(entry) = current.as_mut() {
            if let Some(v) = line.strip_prefix("cat=") {
                entry.category = v.to_string();
            } else if let Some(v) = line.strip_prefix("target=") {
                entry.target = v.to_string();
            } else if let Some(v) = line.strip_prefix("desc=") {
                entry.desc = v.to_string();
            } else if let Some(v) = line.strip_prefix("usage=") {
                entry.usage = v.to_string();
            } else if !line.is_empty() {
                return Err(format!("malformed record line in {}: {line:?}", entry.name));
            }
        } else if !line.is_empty() {
            return Err(format!("record content before first [cmd:]: {line:?}"));
        }
    }
    flush(&mut entries, &mut current);
    if entries.is_empty() {
        return Err("no command records found".to_string());
    }
    for e in &entries {
        if e.category.is_empty() || e.target.is_empty() || e.desc.is_empty() || e.usage.is_empty() {
            return Err(format!("incomplete record for {:?}", e.name));
        }
    }
    Ok(ParsedDb {
        entries,
        checksum_ok,
        declared_count,
    })
}

pub fn find<'a>(entries: &'a [CmdEntry], name: &str) -> Option<&'a CmdEntry> {
    entries.iter().find(|e| e.name == name)
}

pub fn search(entries: &[CmdEntry], term: &str) -> Vec<CmdEntry> {
    let needle = term.to_lowercase();
    entries
        .iter()
        .filter(|e| {
            e.name.to_lowercase().contains(&needle)
                || e.desc.to_lowercase().contains(&needle)
                || e.category.to_lowercase().contains(&needle)
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_limits_mirror_kernel_parser() {
        for e in COMMANDS {
            assert!(e.name.len() <= 24, "name too long: {}", e.name);
            assert!(e.category.len() <= 16, "category too long: {}", e.category);
            assert!(e.target.len() <= 24, "target too long: {}", e.target);
            assert!(
                e.desc.len() <= 64,
                "desc too long: {} ({})",
                e.name,
                e.desc.len()
            );
            assert!(
                e.usage.len() <= 48,
                "usage too long: {} ({})",
                e.name,
                e.usage.len()
            );
        }
    }

    #[test]
    fn render_parse_roundtrip_with_checksum() {
        let text = render(COMMANDS);
        let parsed = parse(&text).unwrap();
        assert!(parsed.checksum_ok);
        assert_eq!(parsed.declared_count, Some(COMMANDS.len()));
        assert_eq!(parsed.entries.len(), COMMANDS.len());
        assert_eq!(parsed.entries[0].name, COMMANDS[0].name);
    }

    #[test]
    fn parse_handles_crlf_and_missing_final_newline() {
        let payload = "[cmd:doctor]\r\ncat=Diag\r\ntarget=aegis:doctor\r\ndesc=Diagnose env\r\nusage=aegis doctor";
        let checksum = sha256_hex(payload.as_bytes());
        let text = format!(
            "# AEGIS64 SDK COMMAND DATABASE\r\n# CHECKSUM: {checksum}\r\n# COMMAND COUNT: 1\r\n\r\n{payload}"
        );
        let parsed = parse(&text).unwrap();
        assert!(parsed.checksum_ok, "CRLF checksum must verify");
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].desc, "Diagnose env");
    }

    #[test]
    fn pad_checksum_detects_tamper() {
        let mut text = render(COMMANDS);
        text.push_str("[cmd:evil]\ncat=X\ntarget=aegis:evil\ndesc=x\nusage=x\n\n");
        let parsed = parse(&text).unwrap();
        assert!(!parsed.checksum_ok);
    }

    #[test]
    fn names_are_unique() {
        let mut names: Vec<&str> = COMMANDS.iter().map(|e| e.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), COMMANDS.len());
    }

    #[test]
    fn on_disk_database_matches_builtin() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdkcmds.dtbase");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!(
                "sdkcmds.dtbase missing at {}: {e} (run: aegis cmd generate)",
                path.display()
            )
        });
        let parsed = parse(&text).unwrap();
        assert!(
            parsed.checksum_ok,
            "sdkcmds.dtbase checksum mismatch (regenerate: aegis cmd generate)"
        );
        assert_eq!(
            parsed.entries.len(),
            COMMANDS.len(),
            "sdkcmds.dtbase count drift (regenerate)"
        );
        for (live, builtin) in parsed.entries.iter().zip(COMMANDS.iter()) {
            assert_eq!(live.name, builtin.name);
            assert_eq!(live.desc, builtin.desc);
            assert_eq!(live.usage, builtin.usage);
        }
    }
}
