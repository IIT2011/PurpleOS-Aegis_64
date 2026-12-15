//! test / run / clean / docs / zyrix / sdk subcommand groups.

use crate::cli::{
    json_escape, sdk_root, templates_dir, Args, CliError, CliResult, EXIT_UNSUPPORTED,
};
use std::path::PathBuf;
use std::process::Command;

// ----- test -----------------------------------------------------------------

pub fn run_test(args: &Args) -> CliResult<()> {
    let dir = PathBuf::from(args.get("app").unwrap_or("."));
    if args.dry_run {
        println!(
            "dry-run: cargo test (in {}) + freestanding build check",
            dir.display()
        );
        return Ok(());
    }
    // Host tests for library-style projects.
    let host_status = Command::new("cargo")
        .arg("test")
        .current_dir(&dir)
        .status()
        .map_err(|e| CliError::new(format!("run cargo test: {e}")))?;
    // Freestanding build is the meaningful check for target-only apps.
    let is_freestanding = dir.join("purple_gui.ld").exists() || dir.join("build.sh").exists();
    let mut build_ok = true;
    if is_freestanding {
        if let Ok(plan) = crate::build_cmd::plan(&dir, "x86_64-unknown-none") {
            let mut cmd = crate::build_cmd::command(&plan);
            build_ok = cmd.status().map(|s| s.success()).unwrap_or(false);
        }
    }
    if host_status.success() && build_ok {
        println!(
            "test OK (host cargo test passed{}; freestanding build {})",
            if is_freestanding {
                "; see cargo output for counts"
            } else {
                ""
            },
            if is_freestanding {
                "passed"
            } else {
                "not applicable (no target markers)"
            }
        );
        Ok(())
    } else {
        Err(CliError::new("test run failed (see cargo output above)"))
    }
}

// ----- run ------------------------------------------------------------------

pub fn run_run(args: &Args) -> CliResult<()> {
    let bundle = args.positional(0).unwrap_or("<bundle.apapplication>");
    let plan = format!(
        "On-target execution is not available from this host command:\n\
         - {bundle} is a freestanding Purple OS bundle; it cannot run on this host OS.\n\
         - On-target run requires a Creator-signed UEFI disk image (kernel repo:\n\
           scripts/build_aegis_efi.py + build_uefi_disk.py, QEMU/OVMF) with the\n\
           publisher enrolled in the signed trust policy.\n\
         - Verify offline first: `aegis inspect {bundle}` and `aegis check`.\n\
         This SDK does not fabricate a host runner or weaken signature checks."
    );
    if args.dry_run {
        println!("dry-run plan:\n{plan}");
        return Ok(());
    }
    eprintln!("{plan}");
    Err(CliError {
        message: "on-target run unsupported from host (see plan above)".into(),
        code: EXIT_UNSUPPORTED,
    })
}

// ----- clean ----------------------------------------------------------------

pub fn run_clean(args: &Args) -> CliResult<()> {
    let dir = PathBuf::from(args.get("app").unwrap_or("."));
    let out_dir = dir.join("out");
    println!("clean {} (cargo artifacts + out/)", dir.display());
    if args.dry_run {
        println!(
            "dry-run: cargo clean (in {}){}",
            dir.display(),
            if out_dir.exists() {
                format!("; remove {}", out_dir.display())
            } else {
                String::new()
            }
        );
        return Ok(());
    }
    let _ = Command::new("cargo")
        .arg("clean")
        .current_dir(&dir)
        .status();
    if out_dir.is_dir() {
        std::fs::remove_dir_all(&out_dir)
            .map_err(|e| CliError::new(format!("remove {}: {e}", out_dir.display())))?;
        println!("removed {}", out_dir.display());
    }
    Ok(())
}

// ----- docs -----------------------------------------------------------------

const DOCS_INDEX: &[(&str, &str)] = &[
    ("SDK/README.md", "SDK overview"),
    ("SDK/JOURNAL.md", "SDK development journal / checkpoints"),
    (
        "SDK/docs/GETTING_STARTED.md",
        "First application walkthrough",
    ),
    ("SDK/docs/CLI_REFERENCE.md", "CLI command reference"),
    (
        "SDK/docs/PURPLE_OS_AND_ABI.md",
        "Platform, ABI, memory and process model",
    ),
    (
        "SDK/docs/APPLICATION_FORMAT.md",
        ".apapplication format and aPXEC notes",
    ),
    (
        "SDK/docs/DRIVER_DEVELOPMENT.md",
        ".apdrv format, ABI, lifecycle, limits",
    ),
    (
        "SDK/docs/SECURITY_AND_TRUST.md",
        "Signing, AegisDetect, fail-closed rules",
    ),
    (
        "SDK/docs/TROUBLESHOOTING.md",
        "Diagnostics and common mistakes",
    ),
    ("SDK/docs/GLOSSARY.md", "Glossary"),
    (
        "SDK/docs/CAPABILITY_MATRIX.md",
        "Implemented / partial / blocked matrix",
    ),
    (
        "SDK/docs/DEV_OS.md",
        "Dev OS + aegis compile (minimal test environment)",
    ),
    (
        "application-format/specification/README.md",
        "APAPP200 summary (canonical spec in kernel repo)",
    ),
    (
        "documentation/architecture/DISCOVERY.md",
        "Upstream-convention discovery audit",
    ),
];

pub fn run_docs(args: &Args) -> CliResult<()> {
    let root = sdk_root();
    if args.json {
        let items: Vec<String> = DOCS_INDEX
            .iter()
            .map(|(p, t)| format!("{{\"path\":\"{}\",\"title\":\"{}\"}}", p, json_escape(t)))
            .collect();
        println!("{{\"docs\":[{}]}}", items.join(","));
        return Ok(());
    }
    println!("Aegis64/PurpleOS SDK documentation\n");
    for (path, title) in DOCS_INDEX {
        let display = match &root {
            Some(r) => r.join(path).display().to_string(),
            None => path.to_string(),
        };
        println!("  {:52} {}", display, title);
    }
    if args.has("open") {
        if let Some(r) = &root {
            let target = r.join("SDK/README.md");
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            let _ = Command::new(opener).arg(&target).spawn();
            println!("\nopened {}", target.display());
        }
    }
    Ok(())
}

// ----- zyrix helpers (validation only — no resolver/installer) -------------

mod zyrix_impl {
    use super::*;
    use crate::cli::sha256_hex;

    pub fn run(args: &Args) -> CliResult<()> {
        let sub = args.positional(0).unwrap_or("help");
        match sub {
            "validate" => validate(args),
            "catalog" => catalog(args),
            "check-manifest" => check_manifest(args),
            _ => {
                println!("aegis zyrix — developer helpers (validation/catalog only)\n\
                    validate          check manifests/applications/catalog.toml\n\
                    catalog <bundle>  emit a catalog entry from a bundle (--status unreleased|stable)\n\
                    check-manifest <app.toml>  validate the reserved [zyrix] table syntax\n\
                    \n\
                    Dependency resolution, installation, and transactions are the\n\
                    kernel-side ZYRIX effort — deliberately not implemented here.");
                if sub == "help" {
                    Ok(())
                } else {
                    Err(CliError::usage(format!("unknown zyrix subcommand {sub:?}")))
                }
            }
        }
    }

    fn validate(args: &Args) -> CliResult<()> {
        let root = sdk_root().ok_or_else(|| CliError::environment("SDK root not found"))?;
        let path = args
            .get("catalog")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("manifests/applications/catalog.toml"));
        let text = std::fs::read_to_string(&path)
            .map_err(|e| CliError::new(format!("read {}: {e}", path.display())))?;
        #[derive(serde::Deserialize)]
        struct Catalog {
            application: Vec<AppEntry>,
        }
        #[derive(serde::Deserialize)]
        struct AppEntry {
            id: String,
            channel: String,
            status: String,
            #[serde(default)]
            #[serde(rename = "package-sha256")]
            package_sha256: Option<String>,
        }
        let catalog: Catalog = toml::from_str(&text)
            .map_err(|e| CliError::new(format!("parse {}: {e}", path.display())))?;
        let mut problems = Vec::new();
        for app in &catalog.application {
            if app.channel != "stable" {
                problems.push(format!(
                    "{}: channel {:?} (only \"stable\" exists)",
                    app.id, app.channel
                ));
            }
            if app.status != "unreleased" && app.status != "stable" {
                problems.push(format!("{}: invalid status {:?}", app.id, app.status));
            }
            if app.status == "stable" {
                match &app.package_sha256 {
                    Some(digest)
                        if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) => {}
                    _ => problems.push(format!(
                        "{}: stable entry without a valid 64-hex package-sha256",
                        app.id
                    )),
                }
            }
        }
        if args.json {
            println!(
                "{{\"catalog\":\"{}\",\"entries\":{},\"problems\":[{}]}}",
                path.display(),
                catalog.application.len(),
                problems
                    .iter()
                    .map(|p| format!("\"{}\"", json_escape(p)))
                    .collect::<Vec<_>>()
                    .join(",")
            );
        } else if problems.is_empty() {
            println!(
                "catalog OK: {} entries in {}",
                catalog.application.len(),
                path.display()
            );
        } else {
            for p in &problems {
                println!("- {p}");
            }
            return Err(CliError::new("catalog validation failed"));
        }
        Ok(())
    }

    fn catalog(args: &Args) -> CliResult<()> {
        let bundle_path = PathBuf::from(args.positionals.get(1).cloned().ok_or_else(|| {
            CliError::usage("usage: aegis zyrix catalog <bundle> [--status unreleased|stable]")
        })?);
        let bytes = std::fs::read(&bundle_path)
            .map_err(|e| CliError::new(format!("read {}: {e}", bundle_path.display())))?;
        let bundle =
            apapplication::Bundle::parse(&bytes, apapplication::MAX_BUNDLE_BYTES, (16384, 16384))
                .map_err(|e| CliError::new(format!("{}: {}", bundle_path.display(), e.as_str())))?;
        let status = args.get("status").unwrap_or("unreleased");
        if status != "unreleased" && status != "stable" {
            return Err(CliError::usage(format!("invalid --status {status}")));
        }
        if status == "stable" && !args.has("confirm-signed") {
            return Err(CliError::new("refusing --status stable without --confirm-signed (stable entries require an owner-signed bundle; see manifests/release/README.md)"));
        }
        println!("[[application]]");
        println!("id = {:?}", bundle.id);
        println!("name = {:?}", bundle.name);
        println!("version-label = {:?}", bundle.version_label);
        println!("author-label = {:?}", bundle.author_label);
        println!("description = {:?}", bundle.description);
        println!("channel = \"stable\"");
        println!("status = {:?}", status);
        println!("package-sha256 = {:?}", sha256_hex(&bytes));
        println!("key-id = {:?}", crate::cli::hex(bundle.key_id));
        println!("capabilities = \"0x{:x}\"", bundle.capabilities);
        println!("initial-size = \"{}x{}\"", bundle.width, bundle.height);
        println!(
            "release-notes = {:?}",
            args.get("release-notes").unwrap_or("")
        );
        eprintln!("note: catalog metadata is discovery data; authenticity is verified by AegisDetect against the trust policy");
        Ok(())
    }

    fn check_manifest(args: &Args) -> CliResult<()> {
        let path = PathBuf::from(
            args.positionals
                .get(1)
                .cloned()
                .ok_or_else(|| CliError::usage("usage: aegis zyrix check-manifest <app.toml>"))?,
        );
        let m = crate::manifest::load(&path)?;
        // The [zyrix] table is reserved/dormant (kernel-side schema). We only
        // verify the file parses as an app manifest; its zyrix fields are
        // reported, never enforced or encoded here.
        let text = std::fs::read_to_string(&path).map_err(|e| CliError::new(e.to_string()))?;
        let has_zyrix = text.contains("[zyrix]");
        println!("manifest OK: {} (id {})", path.display(), m.id);
        if has_zyrix {
            println!("reserved [zyrix] table present: syntax container only — schema owned by kernel-side ZYRIX effort; nothing encoded or enforced by the SDK");
        } else {
            println!("no [zyrix] table (optional, reserved)");
        }
        Ok(())
    }
}

pub fn run_zyrix(args: &Args) -> CliResult<()> {
    zyrix_impl::run(args)
}

// ----- sdk (self) -----------------------------------------------------------

pub fn run_sdk(args: &Args) -> CliResult<()> {
    let sub = args.positional(0).unwrap_or("help");
    match sub {
        "doctor" => crate::doctor::run(args),
        "info" => crate::info::run(args),
        "install" => {
            let root = sdk_root().ok_or_else(|| CliError::environment("SDK root not found: set AEGIS_SDK_ROOT to an Aegis_Purple-Applications checkout"))?;
            let checks = [
                root.join("libraries/apapplication/Cargo.toml").exists(),
                root.join("libraries/apdrv/Cargo.toml").exists(),
                root.join("tools/aegis/Cargo.toml").exists()
                    || root.join("SDK/tools/aegis/Cargo.toml").exists(),
                templates_dir(&root).is_dir(),
            ];
            if args.dry_run {
                println!(
                    "dry-run: verify SDK layout at {} (no downloads, no modifications)",
                    root.display()
                );
                return Ok(());
            }
            if checks.iter().all(|c| *c) {
                println!("SDK layout OK at {}", root.display());
                println!("next steps:");
                println!("  1. rustup target add x86_64-unknown-none   # if `aegis doctor` reports it missing");
                println!("  2. cargo build -p aegis --release            # build this CLI");
                println!("  3. aegis doctor && aegis info");
                println!("No binary installer exists yet; the SDK is used from this checkout.");
                Ok(())
            } else {
                Err(CliError::environment(
                    "SDK layout incomplete (missing libraries/templates) — see `aegis doctor`",
                ))
            }
        }
        "update" => {
            let root = sdk_root()
                .ok_or_else(|| CliError::environment("SDK root not found (set AEGIS_SDK_ROOT)"))?;
            if args.dry_run {
                println!(
                    "dry-run: would report git status of {} (SDK never auto-updates)",
                    root.display()
                );
                return Ok(());
            }
            Err(CliError { message: format!("automatic SDK update is unsupported: update the checkout manually with git (e.g. in {}: git pull). The SDK never modifies itself implicitly.", root.display()), code: EXIT_UNSUPPORTED })
        }
        _ => {
            println!("aegis sdk — SDK self-management\n  doctor | info | install | update\nRun `aegis doctor` for diagnostics.");
            if sub == "help" {
                Ok(())
            } else {
                Err(CliError::usage(format!("unknown sdk subcommand {sub:?}")))
            }
        }
    }
}
