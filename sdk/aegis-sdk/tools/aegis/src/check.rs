//! `aegis check`: validate an application project's manifest and layout.

use crate::cli::{Args, CliError, CliResult, EXIT_FAILURE};
use crate::manifest;
use std::path::PathBuf;

struct Finding {
    level: &'static str, // error | warn
    message: String,
}

pub fn run(args: &Args) -> CliResult<()> {
    let dir = PathBuf::from(args.positional(0).unwrap_or("."));
    let mut findings: Vec<Finding> = Vec::new();
    let err = |findings: &mut Vec<Finding>, msg: String| {
        findings.push(Finding {
            level: "error",
            message: msg,
        })
    };
    let warn = |findings: &mut Vec<Finding>, msg: String| {
        findings.push(Finding {
            level: "warn",
            message: msg,
        })
    };

    let manifest_path = dir.join("app.toml");
    let manifest = match manifest::load(&manifest_path) {
        Ok(m) => Some(m),
        Err(e) => {
            err(&mut findings, e);
            None
        }
    };
    if let Some(m) = &manifest {
        if !apapplication::valid_id(&m.id) {
            err(
                &mut findings,
                format!(
                    "id {:?} is not a canonical app id (lowercase segments, single dots)",
                    m.id
                ),
            );
        }
        if m.id.len() > 21 {
            err(
                &mut findings,
                format!("id {:?} exceeds 21 bytes (PurpleFS path limit)", m.id),
            );
        }
        if m.name.is_empty() || m.name.len() >= 32 {
            err(
                &mut findings,
                "name must be nonempty and fit 32 bytes incl. NUL".into(),
            );
        }
        if m.version.is_empty() || m.version.len() >= 16 {
            err(
                &mut findings,
                "version label must be nonempty and fit 16 bytes incl. NUL".into(),
            );
        }
        match m.caps() {
            Ok(caps) => {
                if caps & !apapplication::CAP_PARSE_MASK != 0 {
                    err(
                        &mut findings,
                        format!("capabilities 0x{caps:x} use bits outside parse mask 0x1f"),
                    );
                }
                if caps & !0x07 != 0 {
                    warn(&mut findings, format!("capabilities 0x{caps:x} exceed today's grantable envelope (0x07); kernel policy will reject at install/launch"));
                }
                if caps & apapplication::CAP_GUI == 0 && (m.width != 0 || m.height != 0) {
                    err(
                        &mut findings,
                        "width/height must be zero without the GUI capability".into(),
                    );
                }
                if caps & apapplication::CAP_GUI != 0 && (m.width == 0 || m.height == 0) {
                    err(
                        &mut findings,
                        "GUI apps need nonzero width and height".into(),
                    );
                }
            }
            Err(e) => err(&mut findings, e),
        }
        if !(1..=3).contains(&m.priority) {
            err(
                &mut findings,
                format!("priority {} outside 1..=3", m.priority),
            );
        } else if m.priority > 2 {
            warn(
                &mut findings,
                "priority 3 exceeds today's policy ceiling (2)".into(),
            );
        }
    }
    if !dir.join("Cargo.toml").exists() {
        err(&mut findings, "Cargo.toml missing".into());
    }
    if !dir.join("build.sh").exists() {
        warn(
            &mut findings,
            "build.sh missing (template convention; cargo build still possible directly)".into(),
        );
    }
    if !dir.join("README.md").exists() {
        warn(&mut findings, "README.md missing".into());
    }

    let failed = findings.iter().any(|f| f.level == "error");
    if args.json {
        let items: Vec<String> = findings
            .iter()
            .map(|f| {
                format!(
                    "{{\"level\":\"{}\",\"message\":\"{}\"}}",
                    f.level,
                    crate::cli::json_escape(&f.message)
                )
            })
            .collect();
        println!(
            "{{\"project\":\"{}\",\"findings\":[{}]}}",
            dir.display(),
            items.join(",")
        );
    } else {
        for f in &findings {
            println!("[{}] {}", f.level, f.message);
        }
        if findings.is_empty() {
            println!(
                "check OK: {} (manifest, layout, capability rules)",
                dir.display()
            );
        }
    }
    if failed {
        return Err(CliError {
            message: "check failed (see findings)".into(),
            code: EXIT_FAILURE,
        });
    }
    Ok(())
}
