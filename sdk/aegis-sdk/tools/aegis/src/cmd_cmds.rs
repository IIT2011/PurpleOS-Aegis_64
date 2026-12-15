//! Registry-backed commands: list / search / which / help / version /
//! completions / cmd (generate|verify|info). Data source is the builtin
//! registry, cross-checked against `SDK/sdkcmds.dtbase` on disk when
//! present (same record format as the kernel's `cmd.dtbase`).

use crate::cli::{dtbase_path, json_escape, sdk_root, Args, CliError, CliResult, EXIT_FAILURE};
use crate::registry::{self, CmdEntry};
use std::path::PathBuf;

/// Path to the on-disk database: $AEGIS_SDK_CMDS_DB, else
/// `<sdk-root>/sdkcmds.dtbase` (new layout; `<sdk-root>/SDK/sdkcmds.dtbase`
/// in the old monorepo layout — see `cli::dtbase_path`).
pub fn db_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("AEGIS_SDK_CMDS_DB") {
        return Some(PathBuf::from(p));
    }
    sdk_root().map(|r| dtbase_path(&r))
}

fn load_disk() -> Option<(registry::ParsedDb, PathBuf)> {
    let path = db_path()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let parsed = registry::parse(&text).ok()?;
    Some((parsed, path))
}

pub fn effective_entries() -> Vec<CmdEntry> {
    // Builtin table is authoritative for dispatch; the disk file is the
    // registered/published copy (verified by `aegis cmd verify`).
    registry::COMMANDS.to_vec()
}

pub fn run_list(args: &Args) -> CliResult<()> {
    let category = args.get("category");
    let owned = effective_entries();
    let entries: Vec<&CmdEntry> = owned
        .iter()
        .filter(|e| category.is_none_or(|c| e.category.eq_ignore_ascii_case(c)))
        .collect();
    if args.json {
        let items: Vec<String> = entries.iter().map(|e| {
            format!("{{\"name\":\"{}\",\"category\":\"{}\",\"target\":\"{}\",\"desc\":\"{}\",\"usage\":\"{}\"}}",
                json_escape(e.name), e.category, e.target, json_escape(e.desc), json_escape(e.usage))
        }).collect();
        println!(
            "{{\"commands\":[{}],\"count\":{}}}",
            items.join(","),
            entries.len()
        );
        return Ok(());
    }
    let mut current_cat = "";
    for e in &entries {
        if e.category != current_cat {
            current_cat = e.category;
            println!("\n[{}]", current_cat);
        }
        println!("  {:24} {}", e.name, e.desc);
    }
    println!(
        "\n{} commands (source: builtin registry; disk: {})",
        entries.len(),
        db_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "<none>".into())
    );
    Ok(())
}

pub fn run_search(args: &Args) -> CliResult<()> {
    let term = args
        .positional(0)
        .ok_or_else(|| CliError::usage("usage: aegis search <term>"))?;
    let hits = registry::search(registry::COMMANDS, term);
    if args.json {
        let items: Vec<String> = hits
            .iter()
            .map(|e| {
                format!(
                    "{{\"name\":\"{}\",\"desc\":\"{}\",\"usage\":\"{}\"}}",
                    json_escape(e.name),
                    json_escape(e.desc),
                    json_escape(e.usage)
                )
            })
            .collect();
        println!(
            "{{\"term\":\"{}\",\"hits\":[{}]}}",
            json_escape(term),
            items.join(",")
        );
        return Ok(());
    }
    if hits.is_empty() {
        println!("no commands matching {term:?} (try `aegis list`)");
        return Err(CliError {
            message: format!("no matches for {term:?}"),
            code: EXIT_FAILURE,
        });
    }
    for e in &hits {
        println!("{:24} {} — {}", e.name, e.desc, e.usage);
    }
    Ok(())
}

pub fn run_which(args: &Args) -> CliResult<()> {
    let name = args
        .positional(0)
        .ok_or_else(|| CliError::usage("usage: aegis which <command>"))?;
    match registry::find(registry::COMMANDS, name) {
        Some(e) => {
            if args.json {
                println!("{{\"name\":\"{}\",\"category\":\"{}\",\"target\":\"{}\",\"desc\":\"{}\",\"usage\":\"{}\"}}", json_escape(e.name), e.category, e.target, json_escape(e.desc), json_escape(e.usage));
            } else {
                println!("{} [{}] -> {}", e.name, e.category, e.target);
                println!("  {}", e.desc);
                println!("  usage: {}", e.usage);
                if let Some((parsed, path)) = load_disk() {
                    let on_disk = parsed.entries.iter().any(|d| d.name == e.name);
                    println!(
                        "  sdkcmds.dtbase ({}): {}",
                        path.display(),
                        if on_disk {
                            "registered"
                        } else {
                            "NOT REGISTERED (run: aegis cmd generate)"
                        }
                    );
                }
            }
            Ok(())
        }
        None => {
            eprintln!("which: {name:?} not found in SDK command registry");
            Err(CliError {
                message: format!("unknown command {name:?}"),
                code: EXIT_FAILURE,
            })
        }
    }
}

pub fn run_version(args: &Args) -> CliResult<()> {
    if args.json {
        println!(
            "{{\"aegis\":\"{}\",\"sdk_root\":\"{}\"}}",
            crate::info::AEGIS_VERSION,
            sdk_root()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        );
    } else {
        println!("aegis {}", crate::info::AEGIS_VERSION);
    }
    Ok(())
}

pub fn run_help(args: &Args) -> CliResult<()> {
    match args.positional(0) {
        Some(topic) => {
            // Delegate text to main's per-command help via stdout print here
            // (kept in sync with dispatch names).
            match topic {
                "doctor" | "info" | "new" | "build" | "check" | "inspect" | "package" | "test" | "run" | "clean" | "docs" | "zyrix" | "sdk" => {
                    print!("{}", crate::command_help(topic));
                    println!();
                }
                "list" => println!("aegis list [--category C] [--json]\nList all SDK commands from the registry (sdkcmds.dtbase)."),
                "search" => println!("aegis search <term> [--json]\nSearch command names/descriptions/categories by keyword."),
                "which" => println!("aegis which <command> [--json]\nLocate a command in sdkcmds.dtbase; exit 1 if absent."),
                "completions" => println!("aegis completions <bash|zsh|fish>\nPrint shell completions generated from the command registry."),
                "cmd" => println!("aegis cmd <generate|verify|info> [--json]\nManage SDK/sdkcmds.dtbase: generate from builtin registry, verify checksum+parity, or show info."),
                "version" | "ver" => println!("aegis version [--json]\nPrint aegis version (--version flag is equivalent)."),
                "help" => println!("aegis help [command]\nShow root help, or help for one command."),
                _ => {
                    eprintln!("help: unknown topic {topic:?} (try `aegis list`)");
                    return Err(CliError { message: format!("unknown help topic {topic:?}"), code: EXIT_FAILURE });
                }
            }
            Ok(())
        }
        None => {
            print!("{}", crate::ROOT_HELP);
            Ok(())
        }
    }
}

pub fn run_completions(args: &Args) -> CliResult<()> {
    let shell = args.positional(0).unwrap_or("bash");
    let names: Vec<&str> = registry::COMMANDS.iter().map(|e| e.name).collect();
    match shell {
        "bash" => {
            println!("# aegis completions (bash) — generated from sdkcmds registry");
            println!("complete -W \"{}\" aegis", names.join(" "));
        }
        "zsh" => {
            println!("#compdef aegis");
            println!("_aegis() {{ local -a commands; commands=({}); _describe 'aegis command' commands; }}", names.join(" "));
            println!("compdef _aegis aegis");
        }
        "fish" => {
            for n in &names {
                let first = n.split(' ').next().unwrap_or(n);
                println!(
                    "complete -c aegis -n \"__fish_use_subcommand\" -a \"{}\"",
                    first
                );
            }
        }
        other => {
            return Err(CliError::usage(format!(
                "unknown shell {other:?} (expected bash|zsh|fish)"
            )))
        }
    }
    Ok(())
}

pub fn run_cmd(args: &Args) -> CliResult<()> {
    let sub = args.positional(0).unwrap_or("info");
    match sub {
        "generate" => {
            let path = db_path().ok_or_else(|| {
                CliError::environment(
                    "cannot locate sdkcmds.dtbase path (set AEGIS_SDK_ROOT or AEGIS_SDK_CMDS_DB)",
                )
            })?;
            if args.dry_run {
                println!(
                    "dry-run: write {} ({} commands, checksum refreshed)",
                    path.display(),
                    registry::COMMANDS.len()
                );
                return Ok(());
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| CliError::new(e.to_string()))?;
            }
            let text = registry::render(registry::COMMANDS);
            std::fs::write(&path, &text)
                .map_err(|e| CliError::new(format!("write {}: {e}", path.display())))?;
            if args.json {
                println!(
                    "{{\"path\":\"{}\",\"commands\":{},\"checksum\":\"{}\"}}",
                    path.display(),
                    registry::COMMANDS.len(),
                    crate::cli::sha256_hex(registry::payload(registry::COMMANDS).as_bytes())
                );
            } else {
                println!(
                    "wrote {} ({} commands)",
                    path.display(),
                    registry::COMMANDS.len()
                );
                println!(
                    "checksum {}",
                    crate::cli::sha256_hex(registry::payload(registry::COMMANDS).as_bytes())
                );
            }
            Ok(())
        }
        "verify" => {
            let Some(path) = db_path() else {
                return Err(CliError::environment(
                    "sdkcmds.dtbase path not found (set AEGIS_SDK_ROOT)",
                ));
            };
            let text = std::fs::read_to_string(&path)
                .map_err(|e| CliError::new(format!("read {}: {e}", path.display())))?;
            let parsed = registry::parse(&text)
                .map_err(|e| CliError::new(format!("parse {}: {e}", path.display())))?;
            let parity = parsed.entries.len() == registry::COMMANDS.len()
                && parsed
                    .entries
                    .iter()
                    .zip(registry::COMMANDS.iter())
                    .all(|(d, b)| d.name == b.name && d.desc == b.desc && d.usage == b.usage);
            if args.json {
                println!("{{\"path\":\"{}\",\"checksum_ok\":{},\"declared_count\":{},\"entries\":{},\"builtin\":{},\"parity\":{}}}",
                    path.display(), parsed.checksum_ok, parsed.declared_count.unwrap_or(0), parsed.entries.len(), registry::COMMANDS.len(), parity);
            } else {
                println!("file      {}", path.display());
                println!(
                    "checksum  {}",
                    if parsed.checksum_ok {
                        "OK"
                    } else {
                        "MISMATCH (regenerate: aegis cmd generate)"
                    }
                );
                println!(
                    "entries   {} (builtin {})",
                    parsed.entries.len(),
                    registry::COMMANDS.len()
                );
                println!(
                    "parity    {}",
                    if parity {
                        "OK"
                    } else {
                        "DRIFT vs builtin registry (regenerate)"
                    }
                );
            }
            if parsed.checksum_ok && parity {
                Ok(())
            } else {
                Err(CliError {
                    message: "sdkcmds.dtbase verification failed".into(),
                    code: EXIT_FAILURE,
                })
            }
        }
        "info" => {
            let path = db_path();
            let disk = load_disk();
            if args.json {
                println!(
                    "{{\"builtin_commands\":{},\"path\":\"{}\",\"on_disk\":{}}}",
                    registry::COMMANDS.len(),
                    path.as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    disk.is_some()
                );
            } else {
                println!("builtin registry : {} commands", registry::COMMANDS.len());
                match (&path, &disk) {
                    (Some(p), Some((parsed, _))) => {
                        println!(
                            "sdkcmds.dtbase   : {} ({} entries, checksum {})",
                            p.display(),
                            parsed.entries.len(),
                            if parsed.checksum_ok { "OK" } else { "MISMATCH" }
                        );
                    }
                    (Some(p), None) => println!(
                        "sdkcmds.dtbase   : {} (missing/unreadable — run: aegis cmd generate)",
                        p.display()
                    ),
                    _ => println!("sdkcmds.dtbase   : path not found (set AEGIS_SDK_ROOT)"),
                }
                println!("note: SHA-256 checksum database (SDK-local); on-target cmd.dtbase uses Creator RSA signing");
            }
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "usage: aegis cmd <generate|verify|info>, got {other:?}"
        ))),
    }
}
