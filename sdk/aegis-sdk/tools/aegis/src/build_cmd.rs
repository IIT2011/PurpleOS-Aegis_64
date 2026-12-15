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
    println!("build OK -> {}/target/{}/release/", dir.display(), target);
    Ok(())
}
