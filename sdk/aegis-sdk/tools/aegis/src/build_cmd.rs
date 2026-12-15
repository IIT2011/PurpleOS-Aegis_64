//! `aegis build`: compile a project with the correct target + linker flags.

use crate::cli::{kernel_root, sdk_root, Args, CliError, CliResult};
use std::path::PathBuf;
use std::process::Command;

pub struct BuildPlan {
    pub dir: PathBuf,
    pub target: String,
    pub release: bool,
    pub linker_script: PathBuf,
    pub features: Vec<String>,
}

pub fn plan(dir: &std::path::Path, target: &str) -> CliResult<BuildPlan> {
    let ld = if dir.join("purple_gui.ld").exists() {
        dir.join("purple_gui.ld")
    } else if let Some(root) = kernel_root() {
        root.join("sdk/gui/purple_gui.ld")
    } else if let Some(root) = sdk_root() {
        root.join("build/common/purple_gui.ld")
    } else {
        return Err(CliError::environment("no linker script found: set AEGIS_SDK_ROOT, PURPLE_OS_ROOT, or place purple_gui.ld in the project"));
    };
    Ok(BuildPlan {
        dir: dir.to_path_buf(),
        target: target.to_string(),
        release: true,
        linker_script: ld,
        features: Vec::new(),
    })
}

pub fn rustflags(ld: &std::path::Path) -> String {
    format!(
        "-C relocation-model=static -C code-model=large -C target-feature=-avx,-avx2 -C link-arg=-T{} -C link-arg=-nostdlib -C link-arg=-static -C link-arg=-z -C link-arg=max-page-size=4096",
        ld.display()
    )
}

pub fn command(plan: &BuildPlan) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.arg("build")
        .args(["--target", &plan.target])
        .env("RUSTFLAGS", rustflags(&plan.linker_script))
        .current_dir(&plan.dir);
    if plan.release {
        cmd.arg("--release");
    }
    if !plan.features.is_empty() {
        cmd.args(["--features", &plan.features.join(",")]);
    }
    cmd
}

/// Extract `target_directory` from `cargo metadata` JSON without a
/// serde_json dependency (stable field, simple string unescaping).
pub fn extract_target_directory(json: &str) -> Option<PathBuf> {
    let marker = "\"target_directory\":\"";
    let start = json.find(marker)? + marker.len();
    let mut out = String::new();
    let mut chars = json[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(PathBuf::from(out)),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            },
            c => out.push(c),
        }
    }
    None
}

/// The cargo target directory for a project: asks cargo itself
/// (`cargo metadata`), so workspace members resolve to the *workspace
/// root* target dir instead of a guessed `<app>/target`.
pub fn cargo_target_directory(dir: &std::path::Path) -> Option<PathBuf> {
    let manifest = dir.join("Cargo.toml");
    if !manifest.exists() {
        return None;
    }
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps", "--manifest-path"])
        .arg(&manifest)
        .current_dir(if dir.is_dir() { dir } else { std::path::Path::new(".") })
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    extract_target_directory(&String::from_utf8_lossy(&output.stdout))
}

/// Locate a built binary, searching (in order): cargo's own
/// `target_directory`, `<dir>/target`, ancestor `target/` dirs
/// (workspace roots), and `$CARGO_TARGET_DIR` — release profile
/// first, then debug. This replaces the old app-local-only guess
/// that broke every workspace-member app (e.g. purple-files, whose
/// ELF lands in the apps-repo root target/).
pub fn locate_elf(
    dir: &std::path::Path,
    binary: &str,
    target: &str,
    release: bool,
) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{binary}.exe")
    } else {
        binary.to_string()
    };
    let profiles: &[&str] = if release { &["release", "debug"] } else { &["debug", "release"] };
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(td) = cargo_target_directory(dir) {
        bases.push(td);
    }
    bases.push(dir.join("target"));
    let abs = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(dir)
    };
    for anc in abs.ancestors().skip(1).take(5) {
        bases.push(anc.join("target"));
    }
    if let Ok(td) = std::env::var("CARGO_TARGET_DIR") {
        if !td.is_empty() {
            bases.push(PathBuf::from(td));
        }
    }
    // Profile-major: a fresh release anywhere beats a stale debug.
    for profile in profiles {
        for base in &bases {
            let cand = base.join(target).join(profile).join(&exe);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn run(args: &Args) -> CliResult<()> {
    let dir = PathBuf::from(args.get("app").unwrap_or("."));
    let target = args
        .get("target")
        .unwrap_or("x86_64-unknown-none")
        .to_string();
    let mut plan = plan(&dir, &target)?;
    if let Some(f) = args.get("features") {
        plan.features = f.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    }
    let mut cmd = command(&plan);
    if args.dry_run {
        let feat = if plan.features.is_empty() {
            String::new()
        } else {
            format!(" --features {}", plan.features.join(","))
        };
        println!(
            "dry-run: (cd {} && RUSTFLAGS={:?} cargo build --target {} --release{})",
            dir.display(),
            rustflags(&plan.linker_script),
            target,
            feat
        );
        return Ok(());
    }
    println!(
        "building {} for {} (linker: {})",
        dir.display(),
        target,
        plan.linker_script.display()
    );
    let status = cmd
        .status()
        .map_err(|e| CliError::environment(format!("failed to run cargo: {e}")))?;
    if !status.success() {
        return Err(CliError::new(format!(
            "cargo build failed with status {status}"
        )));
    }
    let out_dir = cargo_target_directory(&dir)
        .map(|td| td.join(&target).join("release"))
        .unwrap_or_else(|| dir.join("target").join(&target).join("release"));
    println!("build OK -> {}", out_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_target_directory_from_metadata_json() {
        let json = r#"{"packages":[],"workspace_root":"/x","target_directory":"/home/u/proj/target","version":1}"#;
        assert_eq!(extract_target_directory(json), Some(PathBuf::from("/home/u/proj/target")));
        assert_eq!(extract_target_directory("{}"), None);
        let win = r#"{"target_directory":"C:\\Users\\u\\target"}"#;
        assert_eq!(extract_target_directory(win), Some(PathBuf::from(r"C:\Users\u\target")));
    }

    #[test]
    fn locate_elf_finds_workspace_root_release_over_local_debug() {
        let base = std::env::temp_dir().join(format!("aegis-locate-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let app = base.join("applications/my-app");
        std::fs::create_dir_all(app.join("target/x86_64-unknown-none/debug")).unwrap();
        std::fs::write(app.join("target/x86_64-unknown-none/debug/mybin"), "stale").unwrap();
        let ws_elf = base.join("target/x86_64-unknown-none/release/mybin");
        std::fs::create_dir_all(ws_elf.parent().unwrap()).unwrap();
        std::fs::write(&ws_elf, "fresh").unwrap();
        let found = locate_elf(&app, "mybin", "x86_64-unknown-none", true);
        assert_eq!(found, Some(ws_elf), "workspace release must beat local stale debug");
        let _ = std::fs::remove_dir_all(&base);
    }
}
