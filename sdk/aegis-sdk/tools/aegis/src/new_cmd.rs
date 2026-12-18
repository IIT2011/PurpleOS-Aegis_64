//! `aegis new app|driver`: generate a project from an SDK template.

use crate::cli::{sdk_root, templates_dir, Args, CliError, CliResult};
use crate::manifest;
use std::path::{Path, PathBuf};

/// Template names select a direct child of the templates directory; allow
/// only a plain directory-name component (no separators or `..`).
fn validate_template_name(template: &str) -> CliResult<()> {
    if template.is_empty()
        || !template
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(CliError::usage(format!(
            "invalid template name {template:?} (expected a single template directory name)"
        )));
    }
    Ok(())
}

/// Values are substituted verbatim into TOML and Rust string literals:
/// reject anything that could escape the literal or inject a placeholder.
fn validate_sub_value(label: &str, value: &str) -> CliResult<()> {
    if value
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control())
        || value.contains("{{")
        || value.contains("}}")
    {
        return Err(CliError::usage(format!(
            "{label} {value:?} contains characters unsafe for template substitution \
             (quotes, backslashes, control characters or braces)"
        )));
    }
    Ok(())
}

fn relative_path(from_dir: &Path, to: &Path) -> PathBuf {
    // Both paths are made absolute by callers; compute a lexical relative path.
    let from: Vec<_> = from_dir.components().collect();
    let target: Vec<_> = to.components().collect();
    let mut common = 0;
    while common < from.len() && common < target.len() && from[common] == target[common] {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for comp in &target[common..] {
        out.push(comp.as_os_str());
    }
    out
}

fn copy_tree(
    src: &Path,
    dst: &Path,
    subs: &[(&str, String)],
    dry_run: bool,
    log: &mut Vec<String>,
) -> CliResult<()> {
    // Top-level files are written directly into `dst`; it must exist before
    // the first write (only subdirectories were created previously).
    if !dry_run {
        std::fs::create_dir_all(dst).map_err(|e| CliError::new(e.to_string()))?;
    }
    for entry in std::fs::read_dir(src)
        .map_err(|e| CliError::new(format!("read template {}: {e}", src.display())))?
    {
        let entry = entry.map_err(|e| CliError::new(e.to_string()))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let kind = entry
            .file_type()
            .map_err(|e| CliError::new(e.to_string()))?;
        if kind.is_dir() {
            if !dry_run {
                std::fs::create_dir_all(&to).map_err(|e| CliError::new(e.to_string()))?;
            }
            copy_tree(&from, &to, subs, dry_run, log)?;
        } else {
            log.push(format!("  {} -> {}", from.display(), to.display()));
            if !dry_run {
                let bytes = std::fs::read(&from).map_err(|e| CliError::new(e.to_string()))?;
                let mut text = String::from_utf8_lossy(&bytes).into_owned();
                let binary = bytes.contains(&0);
                if !binary {
                    for (key, value) in subs {
                        text = text.replace(key, value);
                    }
                    std::fs::write(&to, text).map_err(|e| CliError::new(e.to_string()))?;
                } else {
                    std::fs::write(&to, &bytes).map_err(|e| CliError::new(e.to_string()))?;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Ok(meta) = entry.metadata() {
                        let _ = std::fs::set_permissions(
                            &to,
                            std::fs::Permissions::from_mode(meta.permissions().mode()),
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn app_id_for(name: &str) -> String {
    name.to_lowercase().replace(['-', '_'], ".")
}

pub fn run_app(args: &Args) -> CliResult<()> {
    let name = args
        .get("name")
        .map(|s| s.to_string())
        .or_else(|| args.positional(0).map(|s| s.to_string()))
        .ok_or_else(|| {
            CliError::usage(
                "usage: aegis new app <name> [--template ui|console|network|minimal] [--dest DIR]",
            )
        })?;
    let template = args.get("template").unwrap_or("ui");
    validate_template_name(template)?;
    let root = sdk_root()
        .ok_or_else(|| CliError::environment("SDK root not found (set AEGIS_SDK_ROOT)"))?;
    let src_tpl = templates_dir(&root).join(format!("app-{template}"));
    if !src_tpl.is_dir() {
        return Err(CliError::usage(format!(
            "unknown app template {template:?} (expected ui|console|network|minimal)"
        )));
    }
    let dest = match args.get("dest") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(&name),
    };
    if dest.exists() && !args.dry_run {
        return Err(CliError::new(format!(
            "destination {} already exists",
            dest.display()
        )));
    }
    let explicit_id = match args.get("id") {
        Some(id) => id.to_string(),
        None => app_id_for(&name),
    };
    manifest::validate_id(&explicit_id)
        .map_err(|e| CliError::usage(format!("{e}; pass --id to override")))?;
    let dest_abs = if dest.is_absolute() {
        dest.clone()
    } else {
        std::env::current_dir().unwrap_or_default().join(&dest)
    };
    let api_rel = relative_path(&dest_abs, &root.join("libraries/purple-application-api"));
    let title = title_for(&name);
    let version = args.get("version").unwrap_or("0.1.0").to_string();
    let api_path = api_rel.display().to_string();
    validate_sub_value("name", &name)?;
    validate_sub_value("--id", &explicit_id)?;
    validate_sub_value("--version", &version)?;
    validate_sub_value("SDK API path", &api_path)?;
    let subs: Vec<(&str, String)> = vec![
        ("{{APP_NAME}}", name.clone()),
        ("{{APP_ID}}", explicit_id.clone()),
        ("{{APP_TITLE}}", title),
        ("{{VERSION}}", version),
        ("__AEGIS_SDK_API__", api_path),
    ];
    let mut log = Vec::new();
    if args.dry_run {
        println!(
            "dry-run: generate app {explicit_id} from template {template} at {}",
            dest.display()
        );
    }
    copy_tree(&src_tpl, &dest, &subs, args.dry_run, &mut log)?;
    for line in &log {
        println!("{line}");
    }
    if !args.dry_run {
        println!(
            "created app {} at {} (template {template})",
            explicit_id,
            dest.display()
        );
        println!("next: cd {} && aegis build && aegis check", dest.display());
    }
    Ok(())
}

fn title_for(name: &str) -> String {
    name.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|s| {
            let mut chars = s.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn run_driver(args: &Args) -> CliResult<()> {
    let name = args
        .get("name")
        .map(|s| s.to_string())
        .or_else(|| args.positional(0).map(|s| s.to_string()))
        .ok_or_else(|| CliError::usage("usage: aegis new driver <name> [--dest DIR]"))?;
    let root = sdk_root()
        .ok_or_else(|| CliError::environment("SDK root not found (set AEGIS_SDK_ROOT)"))?;
    let src_tpl = templates_dir(&root).join("driver-minimal");
    if !src_tpl.is_dir() {
        return Err(CliError::environment(format!(
            "driver template missing at {}",
            src_tpl.display()
        )));
    }
    let dest = match args.get("dest") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(&name),
    };
    if dest.exists() && !args.dry_run {
        return Err(CliError::new(format!(
            "destination {} already exists",
            dest.display()
        )));
    }
    let subs: Vec<(&str, String)> = vec![
        ("{{APP_NAME}}", name.clone()),
        ("{{MODULE_NAME}}", name.to_lowercase()),
        (
            "{{VERSION}}",
            args.get("version").unwrap_or("0.1.0").to_string(),
        ),
    ];
    let mut log = Vec::new();
    if args.dry_run {
        println!("dry-run: generate driver {name} at {}", dest.display());
    }
    copy_tree(&src_tpl, &dest, &subs, args.dry_run, &mut log)?;
    for line in &log {
        println!("{line}");
    }
    if !args.dry_run {
        println!(
            "created driver template at {} (fixture packaging; see its README for ABI limits)",
            dest.display()
        );
    }
    Ok(())
}
