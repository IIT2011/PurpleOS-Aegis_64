//! `aegis doctor` / `aegis sdk doctor`: environment diagnostics.
//! Reports what is present, what is missing, and what is merely advised;
//! never installs or modifies anything.

use crate::cli::{
    dir_writable, dtbase_path, find_devos_source, json_escape, kernel_root, out, sdk_root,
    templates_dir, Args, CliError, CliResult, EXIT_ENVIRONMENT,
};
use std::process::Command;

struct Probe {
    name: &'static str,
    status: &'static str, // ok | missing | warn
    detail: String,
}

fn run_version(program: &str, arg: &str) -> Option<String> {
    let output = Command::new(program).arg(arg).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let text = if text.is_empty() {
        String::from_utf8_lossy(&output.stderr).trim().to_string()
    } else {
        text
    };
    Some(text.lines().next().unwrap_or("").to_string())
}

fn rustup_target_installed(target: &str) -> Option<bool> {
    let output = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(text.lines().any(|l| l.trim() == target))
}

pub fn run(args: &Args) -> CliResult<()> {
    let mut probes: Vec<Probe> = Vec::new();
    let push = |probes: &mut Vec<Probe>, name: &'static str, value: Option<String>, hint: &str| {
        match value {
            Some(v) if !v.is_empty() => probes.push(Probe {
                name,
                status: "ok",
                detail: v,
            }),
            _ => probes.push(Probe {
                name,
                status: "missing",
                detail: hint.to_string(),
            }),
        }
    };
    push(
        &mut probes,
        "cargo",
        run_version("cargo", "--version"),
        "install Rust via https://rustup.rs",
    );
    push(
        &mut probes,
        "rustc",
        run_version("rustc", "--version"),
        "install Rust via https://rustup.rs",
    );
    push(
        &mut probes,
        "python3",
        run_version("python3", "--version"),
        "needed for the canonical kernel packer (package only)",
    );
    push(
        &mut probes,
        "openssl",
        run_version("openssl", "version"),
        "needed to sign APDRV fixtures / kernel packer keys",
    );

    match rustup_target_installed("x86_64-unknown-none") {
        Some(true) => probes.push(Probe {
            name: "target x86_64-unknown-none",
            status: "ok",
            detail: "installed".into(),
        }),
        Some(false) => probes.push(Probe {
            name: "target x86_64-unknown-none",
            status: "missing",
            detail: "run: rustup target add x86_64-unknown-none".into(),
        }),
        None => probes.push(Probe {
            name: "target x86_64-unknown-none",
            status: "warn",
            detail: "rustup not queried (target may come from a toolchain file)".into(),
        }),
    }

    match sdk_root() {
        Some(root) => {
            probes.push(Probe {
                name: "sdk root",
                status: "ok",
                detail: root.display().to_string(),
            });
            let ld = root.join("build/common/purple_gui.ld");
            probes.push(Probe {
                name: "linker script (vendored copy)",
                status: if ld.exists() { "ok" } else { "missing" },
                detail: ld.display().to_string(),
            });
            let db = dtbase_path(&root);
            probes.push(Probe {
                name: "sdkcmds.dtbase registry",
                status: if db.exists() { "ok" } else { "warn" },
                detail: if db.exists() {
                    db.display().to_string()
                } else {
                    "missing (run: aegis cmd generate)".to_string()
                },
            });
            let templates = templates_dir(&root);
            probes.push(Probe {
                name: "templates",
                status: if templates.is_dir() { "ok" } else { "missing" },
                detail: templates.display().to_string(),
            });
            match find_devos_source(&root) {
                Some(devos) => {
                    let writable_note = if dir_writable(&devos) {
                        ""
                    } else {
                        " (read-only: copied to writable cache on compile)"
                    };
                    probes.push(Probe {
                        name: "dev OS copy (devos)",
                        status: "ok",
                        detail: format!("{}{writable_note}", devos.display()),
                    });
                }
                None => probes.push(Probe {
                    name: "dev OS copy (devos)",
                    status: "warn",
                    detail: "not found (compile needs it: clone PurpleOS-Aegis_64 or set PURPLE_STUDIO_SDK_ROOT)"
                        .into(),
                }),
            }
        }
        None => probes.push(Probe {
            name: "sdk root",
            status: "missing",
            detail:
                "not found: set AEGIS_SDK_ROOT to a checkout containing libraries/apapplication"
                    .into(),
        }),
    }

    match kernel_root() {
        Some(root) => probes.push(Probe { name: "kernel checkout (canonical packer)", status: "ok", detail: root.display().to_string() }),
        None => probes.push(Probe {
            name: "kernel checkout (canonical packer)",
            status: "warn",
            detail: "PURPLE_OS_ROOT unset/invalid — ELF→APEXEC conversion for `aegis package` unavailable (ap-pack APEXEC path still works)".into(),
        }),
    }

    match run_version("qemu-system-x86_64", "--version") {
        Some(v) => probes.push(Probe { name: "qemu-system-x86_64", status: "ok", detail: v.lines().next().unwrap_or("").to_string() }),
        None => probes.push(Probe { name: "qemu-system-x86_64", status: "warn", detail: "not found — on-target run/testing unavailable (build/format validation still works)".into() }),
    }

    let hard_missing = probes.iter().any(|p| {
        p.status == "missing" && (p.name == "cargo" || p.name == "rustc" || p.name == "sdk root")
    });

    if args.json {
        let items: Vec<String> = probes
            .iter()
            .map(|p| {
                format!(
                    "{{\"name\":\"{}\",\"status\":\"{}\",\"detail\":\"{}\"}}",
                    json_escape(p.name),
                    p.status,
                    json_escape(&p.detail)
                )
            })
            .collect();
        out(true, "", &format!("{{\"probes\":[{}]}}", items.join(",")));
    } else {
        println!("aegis doctor — environment diagnostics\n");
        for p in &probes {
            let mark = match p.status {
                "ok" => "[ok]  ",
                "warn" => "[warn]",
                _ => "[miss]",
            };
            println!("{} {:38} {}", mark, p.name, p.detail);
        }
        println!();
        if hard_missing {
            println!("Required components are missing; fix the [miss] items above.");
        } else {
            println!("Core requirements satisfied. [warn] items limit optional workflows only.");
        }
    }
    if hard_missing {
        return Err(CliError {
            message: "required SDK components missing (see doctor output)".into(),
            code: EXIT_ENVIRONMENT,
        });
    }
    Ok(())
}
