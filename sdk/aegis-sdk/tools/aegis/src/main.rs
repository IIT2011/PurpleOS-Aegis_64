//! `aegis` — Aegis64/PurpleOS native SDK command-line tool.
//!
//! Thin dispatch over focused modules (doctor/info/new/build/check/
//! inspect/package/test/run/clean/docs/zyrix/sdk). Honest capabilities:
//! build/validate/package run for real; on-target run and ZYRIX
//! install/resolution are reported as blocked with instructions instead
//! of being faked. Exit codes: 0 ok, 1 failure, 2 usage, 3 unsupported,
//! 4 environment missing.

mod apexec;
mod build_cmd;
mod check;
mod cli;
mod cmd_cmds;
mod compile_cmds;
mod doctor;
mod info;
mod inspect;
mod manifest;
mod misc_cmds;
mod new_cmd;
mod package;
mod registry;

use cli::{Args, CliError, EXIT_OK};
use std::process::ExitCode;

const ROOT_HELP: &str = "\
aegis — Aegis64/PurpleOS SDK

USAGE:
  aegis <command> [options] [--json] [--dry-run]
  aegis sdk <doctor|info|install|update> [options]

COMMANDS:
  doctor                 Diagnose toolchain/SDK environment
  info                   Print SDK, target, and format facts
  new app <name>         Generate an application from a template
                         (--template ui|console|network|minimal, --dest, --id, --version)
  new driver <name>      Generate a driver template (fixture packaging)
  build                  Build a project for x86_64-unknown-none
                         (--app DIR, --target T)
  check                  Validate app.toml + project layout (app dir)
  inspect <file>         Inspect .apapplication / .apdrv / GPU bundle
                         (--pubkey for signature check)
  package                Sign a bundle (--apexec + --key|--dev-key, or
                         --elf + --key-pem with PURPLE_OS_ROOT)
  test                   Host tests + freestanding build check (--app DIR)
  run                    On-target run guidance (blocked on host; see help)
  clean                  cargo clean + remove out/ (--app DIR)
  compile                Build+package app into the dev OS and rebuild its image (--run to boot QEMU)
  docs                   List SDK documentation (--open to open overview)
  zyrix <sub>            Helpers: validate | catalog | check-manifest
  sdk <sub>              doctor | info | install | update
  list                   List all commands (from sdkcmds.dtbase registry)
  search <term>          Search commands by keyword
  which <command>        Locate a command in the registry
  completions <shell>    Shell completions (bash|zsh|fish)
  cmd <sub>              Manage sdkcmds.dtbase (generate|verify|info)
  help [command]         Show help (same as --help)
  version                Print aegis version (alias: ver, --version)

GLOBAL OPTIONS:
  --json                 Machine-readable output where supported
  --dry-run              Print the plan; modify nothing
  --help, -h             Help (per-command with `aegis <command> --help`)
  --version              Print aegis version

EXIT CODES: 0 ok · 1 failure · 2 usage · 3 unsupported/blocked · 4 environment

Security: AegisDetect (kernel) is the trust authority. This tool mirrors
format/signature checks offline; it never grants trust or capabilities.
";

fn command_help(command: &str) -> &'static str {
    match command {
        "doctor" => "aegis doctor [--json]\nDiagnose: cargo/rustc, x86_64-unknown-none target, SDK root, linker script, kernel packer (PURPLE_OS_ROOT), QEMU. Exit 4 if core requirements are missing.",
        "info" => "aegis info [--json]\nPrint SDK version, target, ABI and format facts.",
        "new" => "aegis new app <name> [--template ui|console|network|minimal] [--dest DIR] [--id ID] [--version X.Y.Z] [--dry-run]\naegis new driver <name> [--dest DIR] [--dry-run]\nGenerate a buildable project from SDK/templates. App ids derive from the name (kebab → dotted) unless --id is given.",
        "build" => "aegis build [--app DIR] [--target T] [--dry-run]\nRuns cargo build --target x86_64-unknown-none --release with Purple GUI RUSTFLAGS (linker script from project, PURPLE_OS_ROOT, or SDK copy).",
        "check" => "aegis check [DIR] [--json]\nValidate app.toml (id rules, capabilities mask/window geometry, priority) and project layout. Exit 1 on errors.",
        "inspect" => "aegis inspect <file> [--pubkey KEY] [--json]\nInspect .apapplication (APAPP200), .apdrv (APDRV100 v3), or APDRVGPU bundles. --pubkey (32-byte file or 64 hex) verifies the Ed25519 signature offline.",
        "package" => "aegis package [--app DIR] (--apexec FILE --key SEED | --apexec FILE --dev-key | --elf FILE --key-pem PEM) [--resources F] [--metadata F] [--out F] [--dry-run] [--json]\nSigns and re-validates the bundle. --dev-key is development-only and clearly warned. ELF path delegates conversion to the kernel packer via $PURPLE_OS_ROOT.",
        "test" => "aegis test [--app DIR] [--dry-run]\nRuns cargo test, plus a freestanding build check for target-only projects.",
        "run" => "aegis run <bundle> [--dry-run]\nOn-target execution requires a signed UEFI disk (kernel flow). Prints the exact plan; exits 3 unsupported on host (0 with --dry-run).",
        "clean" => "aegis clean [--app DIR] [--dry-run]\ncargo clean plus removal of the project's out/ directory.",
        "compile" => "aegis compile [--app DIR] [--run] [--bundle-only] [--key SEED|--dev-key] [--display D] [--memory M] [--embed|--zyrix-stage]\nDev loop: build app -> APEXEC -> dev bundle staged in SDK/devos (default: NOT pre-installed — in the guest run `zyrix install <id>` then `launch <id>`; --embed legacy pre-installs+auto-registers) -> rebuild dev kernel+image -> optional QEMU boot. Unsigned apps are allowed in DEV-OS (watermarked dev builds only); terminal is always the one preinstalled app.",
        "docs" => "aegis docs [--open] [--json]\nList SDK documentation paths.",
        "zyrix" => "aegis zyrix validate [--catalog F] [--json]\naegis zyrix catalog <bundle> [--status unreleased|stable] [--confirm-signed]\naegis zyrix check-manifest <app.toml>\nValidation/catalog helpers only. No resolution, installation, or transactions (kernel-side ZYRIX).",
        "sdk" => "aegis sdk doctor|info|install|update [--dry-run] [--json]\ninstall = verify layout + next steps (no downloads). update = guidance only; SDK never auto-updates (exit 3).",
        "list" => "aegis list [--category C] [--json]\nList all SDK commands from the builtin registry (sdkcmds.dtbase mirror).",
        "search" => "aegis search <term> [--json]\nSearch command names, descriptions, and categories by keyword.",
        "which" => "aegis which <command> [--json]\nLocate a command in sdkcmds.dtbase; exit 1 if absent.",
        "completions" => "aegis completions <bash|zsh|fish>\nPrint shell completions generated from the command registry.",
        "cmd" => "aegis cmd <generate|verify|info> [--json]\nManage SDK/sdkcmds.dtbase (same record format as kernel cmd.dtbase, SHA-256 checksum instead of Creator RSA).",
        "help" => "aegis help [command]\nShow root help or per-command help (equivalent to --help).",
        "version" => "aegis version [--json]\nPrint aegis version (equivalent to --version).",
        "pkg" => "aegis pkg ...\nAlias for `aegis package` (same flags).",
        _ => ROOT_HELP,
    }
}

fn dispatch(top: &Args, argv: &[String]) -> Result<(), CliError> {
    let tokens: Vec<&String> = argv.iter().skip(1).collect();
    let cmd_index = tokens.iter().position(|t| !t.starts_with('-'));
    let command: String = cmd_index.map(|i| tokens[i].clone()).unwrap_or_default();
    let wants_help = tokens.iter().any(|t| *t == "--help" || *t == "-h");
    if wants_help {
        if matches!(
            command.as_str(),
            "doctor"
                | "info"
                | "new"
                | "build"
                | "check"
                | "inspect"
                | "package"
                | "pkg"
                | "test"
                | "run"
                | "clean"
                | "compile"
                | "docs"
                | "zyrix"
                | "sdk"
                | "list"
                | "search"
                | "which"
                | "completions"
                | "cmd"
                | "help"
                | "version"
        ) {
            println!("{}", command_help(&command));
        } else {
            print!("{ROOT_HELP}");
        }
        return Ok(());
    }
    if tokens.iter().any(|t| *t == "--version" || *t == "-V") {
        println!("aegis {}", info::AEGIS_VERSION);
        return Ok(());
    }
    let rest: Vec<String> = match cmd_index {
        Some(i) => tokens.iter().skip(i + 1).map(|s| (*s).clone()).collect(),
        None => Vec::new(),
    };
    let sub_args = Args::parse(&rest);
    let mut merged = sub_args;
    merged.json = merged.json || top.json;
    merged.dry_run = merged.dry_run || top.dry_run;
    match command.as_str() {
        "doctor" => doctor::run(&merged),
        "info" => info::run(&merged),
        "new" => match merged.positional(0) {
            Some("app") => {
                let mut a2 = Args::parse(&rest[1..]);
                a2.json = a2.json || merged.json;
                a2.dry_run = a2.dry_run || merged.dry_run;
                new_cmd::run_app(&a2)
            }
            Some("driver") => {
                let mut a2 = Args::parse(&rest[1..]);
                a2.json = a2.json || merged.json;
                a2.dry_run = a2.dry_run || merged.dry_run;
                new_cmd::run_driver(&a2)
            }
            _ => Err(CliError::usage(
                "usage: aegis new app <name> | aegis new driver <name>",
            )),
        },
        "build" => build_cmd::run(&merged),
        "check" => check::run(&merged),
        "inspect" => inspect::run(&merged),
        "package" => package::run(&merged),
        "test" => misc_cmds::run_test(&merged),
        "run" => misc_cmds::run_run(&merged),
        "clean" => misc_cmds::run_clean(&merged),
        "compile" => compile_cmds::run(&merged),
        "docs" => misc_cmds::run_docs(&merged),
        "zyrix" => misc_cmds::run_zyrix(&merged),
        "sdk" => misc_cmds::run_sdk(&merged),
        "list" => cmd_cmds::run_list(&merged),
        "search" => cmd_cmds::run_search(&merged),
        "which" => cmd_cmds::run_which(&merged),
        "completions" => cmd_cmds::run_completions(&merged),
        "cmd" => cmd_cmds::run_cmd(&merged),
        "help" => cmd_cmds::run_help(&merged),
        "version" | "ver" => cmd_cmds::run_version(&merged),
        "pkg" => package::run(&merged),
        "" => {
            print!("{ROOT_HELP}");
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "unknown command {other:?} (try `aegis --help`)"
        ))),
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    if argv.len() < 2 {
        print!("{ROOT_HELP}");
        return ExitCode::from(EXIT_OK as u8);
    }
    let top = Args::parse(&argv[1..]);
    match dispatch(&top, &argv) {
        Ok(()) => ExitCode::from(EXIT_OK as u8),
        Err(e) => {
            eprintln!("aegis: {}", e.message);
            ExitCode::from(e.code.clamp(1, 255) as u8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_texts_present_for_every_command() {
        for cmd in [
            "doctor", "info", "new", "build", "check", "inspect", "package", "test", "run",
            "clean", "docs", "zyrix", "sdk",
        ] {
            assert!(
                command_help(cmd).contains("aegis"),
                "help missing for {cmd}"
            );
        }
    }

    #[test]
    fn app_id_derivation() {
        assert_eq!(new_cmd::app_id_for("my-app"), "my.app");
        assert_eq!(new_cmd::app_id_for("hello_purple"), "hello.purple");
    }
}
