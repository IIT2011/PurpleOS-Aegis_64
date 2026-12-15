//! `aegis compile`: the developer loop for the minimal dev OS.
//!
//! Pipeline: build app ELF (freestanding) → ELF→APEXEC (builtin converter,
//! byte-compatible with the kernel packer) → assemble `.apapplication`
//! (unsigned by default for dev, or `--key`/`--dev-key` signed) → embed
//! into `SDK/devos/devapps/` → rebuild the dev kernel + signed dev image
//! (ephemeral Creator key, scripts in the devos copy) → optionally boot
//! QEMU. The dev OS gates unsigned launches behind a runtime confirmation
//! prompt; production Purple OS is never involved. See SDK/docs/DEV_OS.md.

use crate::apexec;
use crate::cli::{sdk_root, sha256_hex, Args, CliError, CliResult, EXIT_ENVIRONMENT};
use crate::manifest;
use apapplication::{assemble, key_id_for_pubkey, signed_message, ManifestFields};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use std::path::{Path, PathBuf};
use std::process::Command;

fn devos_root() -> CliResult<PathBuf> {
    let root = sdk_root()
        .ok_or_else(|| CliError::environment("SDK root not found (set AEGIS_SDK_ROOT)"))?;
    let devos = [root.join("devos"), root.join("SDK/devos")]
        .into_iter()
        .find(|p| p.join("Cargo.toml").exists())
        .unwrap_or_else(|| root.join("devos"));
    if !devos.join("Cargo.toml").exists() {
        return Err(CliError::environment(format!(
            "dev OS copy not found at {}",
            devos.display()
        )));
    }
    Ok(devos)
}

fn run_checked(cmd: &mut Command, what: &str) -> CliResult<()> {
    println!("$ {what}");
    let status = cmd
        .status()
        .map_err(|e| CliError::new(format!("{what}: {e}")))?;
    if !status.success() {
        return Err(CliError::new(format!("{what} failed with status {status}")));
    }
    Ok(())
}

fn ensure_dev_key(devos: &Path) -> CliResult<PathBuf> {
    let key = devos.join("keys/creator_private_key.pem");
    if key.exists() {
        return Ok(key);
    }
    if let Some(parent) = key.parent() {
        std::fs::create_dir_all(parent).map_err(|e| CliError::new(e.to_string()))?;
    }
    let status = Command::new("openssl")
        .args([
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
        ])
        .arg(&key)
        .status()
        .map_err(|e| CliError::environment(format!("openssl genpkey: {e}")))?;
    if !status.success() {
        return Err(CliError::environment(
            "openssl failed to generate the dev Creator key (see SDK/docs/DEV_OS.md)",
        ));
    }
    println!(
        "generated ephemeral DEV Creator key at {} (gitignored; dev-os only)",
        key.display()
    );
    Ok(key)
}

/// Swap CREATOR_RSA_MODULUS in the devos copy to match the dev key
/// (same technique as kernel CI). Idempotent.
fn swap_modulus(devos: &Path, key: &Path) -> CliResult<()> {
    let output = Command::new("openssl")
        .args(["rsa", "-in"])
        .arg(key)
        .args(["-noout", "-modulus"])
        .output()
        .map_err(|e| CliError::new(format!("openssl rsa: {e}")))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let hex_modulus = text
        .trim()
        .strip_prefix("Modulus=")
        .ok_or_else(|| CliError::new("unexpected openssl modulus output"))?;
    let modulus: Vec<u8> = (0..hex_modulus.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex_modulus[i..i + 2], 16))
        .collect::<Result<Vec<u8>, _>>()
        .map_err(|_| CliError::new("bad modulus hex"))?;
    if modulus.len() != 256 {
        return Err(CliError::new("dev key is not RSA-2048"));
    }
    let rows: Vec<String> = modulus
        .chunks(16)
        .map(|c| {
            c.iter()
                .map(|b| format!("0x{b:02x}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect();
    let replacement = format!(
        "pub const CREATOR_RSA_MODULUS: [u8; 256] = [\n    {},\n];",
        rows.join(",\n    ")
    );
    let path = devos.join("src/crypto/creator.rs");
    let src = std::fs::read_to_string(&path).map_err(|e| CliError::new(e.to_string()))?;
    let start = src
        .find("pub const CREATOR_RSA_MODULUS")
        .ok_or_else(|| CliError::new("modulus constant not found in devos copy"))?;
    let end = src[start..]
        .find("];")
        .map(|i| start + i + 2)
        .ok_or_else(|| CliError::new("modulus constant end not found"))?;
    let new_src = format!("{}{}{}", &src[..start], replacement, &src[end..]);
    if new_src != src {
        std::fs::write(&path, new_src).map_err(|e| CliError::new(e.to_string()))?;
        println!("dev modulus synced in devos copy");
    }
    Ok(())
}

fn regenerate_embedded_registry(devos: &Path) -> CliResult<Vec<String>> {
    let apps_dir = devos.join("devapps");
    let mut bundles: Vec<(String, PathBuf)> = Vec::new();
    if apps_dir.is_dir() {
        for entry in std::fs::read_dir(&apps_dir).map_err(|e| CliError::new(e.to_string()))? {
            let entry = entry.map_err(|e| CliError::new(e.to_string()))?;
            let path = entry.path();
            if path.extension().map_or(false, |e| e == "apapplication") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    bundles.push((stem.to_string(), path));
                }
            }
        }
    }
    bundles.sort();
    let mut text = String::from("//! GENERATED by `aegis compile` — do not edit by hand.\n\npub static DEV_APPS: &[(&str, &[u8])] = &[\n");
    for (id, _) in &bundles {
        text.push_str(&format!(
            "    ({id:?}, include_bytes!(\"../../devapps/{id}.apapplication\")),\n"
        ));
    }
    text.push_str("];\n");
    let out = devos.join("src/kernel/dev_apps_generated.rs");
    std::fs::write(&out, text).map_err(|e| CliError::new(e.to_string()))?;
    Ok(bundles.into_iter().map(|(id, _)| id).collect())
}

pub fn run(args: &Args) -> CliResult<()> {
    let app_dir = PathBuf::from(args.get("app").unwrap_or("."));
    let devos = devos_root()?;
    let manifest = manifest::load(&app_dir.join("app.toml"))?;
    let app_id = manifest.id.clone();

    // 1. Build the app ELF (reuse build_cmd planning for linker flags).
    if !args.has("skip-app-build") {
        let mut plan = crate::build_cmd::plan(&app_dir, "x86_64-unknown-none")?;
        if let Some(f) = args.get("features") {
            plan.features = f.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }
        let mut cmd = crate::build_cmd::command(&plan);
        if args.dry_run {
            println!(
                "dry-run: build app in {} then embed into devos and rebuild dev image",
                app_dir.display()
            );
            return Ok(());
        }
        println!("building app {} …", app_dir.display());
        run_checked(&mut cmd, "cargo build (app)")?;
    }
    let elf_path = match args.get("elf") {
        Some(p) => PathBuf::from(p),
        None => app_dir
            .join("target/x86_64-unknown-none/release")
            .join(manifest.binary_name()),
    };
    let elf = std::fs::read(&elf_path).map_err(|e| {
        CliError::new(format!(
            "read {}: {e} (run `aegis build` first)",
            elf_path.display()
        ))
    })?;

    // 2. ELF -> APEXEC (builtin; exporter-compatible with kernel packer).
    let stack = if manifest.stack == 0 {
        262144
    } else {
        manifest.stack
    };
    let apexec_bytes = apexec::elf_to_apexec_v1(&elf, stack)?;

    // 3. Assemble bundle: unsigned (zero signature) by default for dev;
    //    --key SEED / --dev-key signs (still prompt-gated: no policy entry).
    let resources = match args.get("resources") {
        Some(p) => std::fs::read(p).map_err(|e| CliError::new(format!("read {p}: {e}")))?,
        None => Vec::new(),
    };
    let fields = ManifestFields {
        id: &manifest.id,
        name: &manifest.name,
        version_label: &manifest.version,
        author_label: &manifest.author,
        description: if manifest.description.is_empty() {
            &manifest.name
        } else {
            &manifest.description
        },
        capabilities: manifest.caps()?,
        priority: manifest.priority,
        width: manifest.width,
        height: manifest.height,
    };
    let signing: Option<SigningKey> = if args.has("dev-key") {
        let mut rng = rand_core::OsRng;
        Some(SigningKey::generate(&mut rng))
    } else if let Some(seed_path) = args.get("key") {
        let seed_bytes = std::fs::read(seed_path)
            .map_err(|e| CliError::new(format!("read {seed_path}: {e}")))?;
        let seed: [u8; 32] = seed_bytes
            .try_into()
            .map_err(|_| CliError::new("signing seed must be 32 bytes"))?;
        Some(SigningKey::from_bytes(&seed))
    } else {
        None
    };
    let key_id = match &signing {
        Some(s) => key_id_for_pubkey(&VerifyingKey::from(s).to_bytes()),
        None => [0u8; 32],
    };
    let unsigned = assemble(&fields, &apexec_bytes, &resources, &[], &key_id, &[0u8; 64])
        .map_err(|e| CliError::new(e.as_str().to_string()))?;
    let bundle = match &signing {
        Some(s) => {
            let message =
                signed_message(&unsigned).map_err(|e| CliError::new(e.as_str().to_string()))?;
            let sig = s.sign(&message);
            assemble(
                &fields,
                &apexec_bytes,
                &resources,
                &[],
                &key_id,
                &sig.to_bytes(),
            )
            .map_err(|e| CliError::new(e.as_str().to_string()))?
        }
        None => unsigned,
    };
    apapplication::Bundle::parse(&bundle, apapplication::MAX_BUNDLE_BYTES, (16384, 16384))
        .map_err(|e| CliError::new(format!("assembled bundle does not parse: {}", e.as_str())))?;

    // 4. Embed into devos + regenerate registry (all bundles in devapps/).
    let apps_dir = devos.join("devapps");
    std::fs::create_dir_all(&apps_dir).map_err(|e| CliError::new(e.to_string()))?;
    let embedded_path = apps_dir.join(format!("{app_id}.apapplication"));
    std::fs::write(&embedded_path, &bundle)
        .map_err(|e| CliError::new(format!("write {}: {e}", embedded_path.display())))?;
    let embedded_ids = regenerate_embedded_registry(&devos)?;
    println!(
        "embedded {} ({} bytes, sha256 {}) into dev OS",
        embedded_path.display(),
        bundle.len(),
        sha256_hex(&bundle)
    );
    println!("devapps now: {}", embedded_ids.join(", "));

    if args.has("bundle-only") {
        println!("bundle-only: skipping dev kernel rebuild (--run unavailable)");
        return Ok(());
    }
    if args.dry_run {
        println!(
            "dry-run: rebuild dev kernel + image in {} (skipped)",
            devos.display()
        );
        return Ok(());
    }

    // 5. Rebuild dev kernel + signed dev image (ephemeral dev Creator key).
    let key = ensure_dev_key(&devos)?;
    swap_modulus(&devos, &key)?;
    let mut build = Command::new("python3");
    build
        .arg(devos.join("scripts/build_aegis_efi.py"))
        .args([
            "--build-kernel",
            "--kernel-feature",
            "dev-os",
            "--development",
            "--signing-key",
        ])
        .arg(&key)
        .env("RUSTC_BOOTSTRAP", "1")
        .current_dir(&devos);
    run_checked(&mut build, "build_aegis_efi.py (dev kernel + loader)")?;
    let mut gen = Command::new("python3");
    gen.arg(devos.join("scripts/generate_cmd_dtbase.py"))
        .arg("build/cmd.dtbase")
        .current_dir(&devos);
    run_checked(&mut gen, "generate_cmd_dtbase.py")?;
    let mut disk = Command::new("python3");
    disk.arg(devos.join("build/mkpfs2_disk"))
        .arg("build/dev-system.img")
        .args(["--signing-key"])
        .arg(&key)
        .args([
            "--kernel",
            "target/x86_64-unknown-none/debug/aegis64",
            "--kernel-signature",
            "target/kernel.sig",
        ])
        .current_dir(&devos);
    run_checked(&mut disk, "mkpfs2_disk (dev system image)")?;
    let mut uefi = Command::new("python3");
    uefi.arg(devos.join("scripts/build_uefi_disk.py"))
        .args([
            "--development",
            "--loader",
            "target/Aegisx64.efi",
            "--system-disk",
            "build/dev-system.img",
            "build/dev-uefi.img",
        ])
        .current_dir(&devos);
    run_checked(&mut uefi, "build_uefi_disk.py (dev UEFI disk)")?;
    println!(
        "dev image ready: {}",
        devos.join("build/dev-uefi.img").display()
    );

    // 6. Optional QEMU boot.
    if args.has("run") {
        run_qemu(&devos, args)?;
    } else {
        println!("next: aegis compile --run   (or boot build/dev-uefi.img in QEMU; in-shell: `zyrix list`, `launch {app_id}`)");
    }
    Ok(())
}

pub fn run_qemu(devos: &Path, args: &Args) -> CliResult<()> {
    let image = devos.join("build/dev-uefi.img");
    if !image.exists() {
        return Err(CliError {
            message: format!(
                "dev image missing ({}); run `aegis compile` first",
                image.display()
            ),
            code: EXIT_ENVIRONMENT,
        });
    }
    let (code_fw, vars_src) = find_ovmf().ok_or_else(|| CliError {
        message: "OVMF firmware not found (looked in /usr/share/OVMF, /usr/share/edk2/x64, kernel firmware/ dir)".into(),
        code: EXIT_ENVIRONMENT,
    })?;
    let display = args.get("display").unwrap_or("none");
    let memory = args.get("memory").unwrap_or("256M");
    let vars_copy = std::env::temp_dir().join("aegis-devos-ovmf-vars.fd");
    std::fs::copy(&vars_src, &vars_copy)
        .map_err(|e| CliError::new(format!("copy OVMF vars: {e}")))?;
    println!("booting dev OS in QEMU (display={display}, memory={memory}) — type `zyrix list`, then `launch <id>`, confirm the prompt with Y");
    let mut cmd = Command::new("qemu-system-x86_64");
    cmd.args(["-machine", "q35", "-m", memory])
        .args([
            "-drive",
            &format!(
                "if=pflash,unit=0,format=raw,readonly=on,file={}",
                code_fw.display()
            ),
        ])
        .args([
            "-drive",
            &format!("if=pflash,unit=1,format=raw,file={}", vars_copy.display()),
        ])
        .args([
            "-drive",
            &format!("file={},format=raw,index=0,media=disk", image.display()),
        ])
        .args(["-serial", "stdio", "-display", display, "-no-reboot"]);
    if let Some(extra) = args.get("qemu-args") {
        for part in extra.split_whitespace() {
            cmd.arg(part);
        }
    }
    let status = cmd
        .status()
        .map_err(|e| CliError::new(format!("run qemu-system-x86_64: {e}")))?;
    println!("qemu exited with status {status}");
    Ok(())
}

fn find_ovmf() -> Option<(PathBuf, PathBuf)> {
    let candidates = [
        (
            "/usr/share/OVMF/OVMF_CODE.fd",
            "/usr/share/OVMF/OVMF_VARS.fd",
        ),
        (
            "/usr/share/OVMF/OVMF_CODE_4M.fd",
            "/usr/share/OVMF/OVMF_VARS_4M.fd",
        ),
        (
            "/usr/share/OVMF/x64/OVMF_CODE.fd",
            "/usr/share/OVMF/x64/OVMF_VARS.fd",
        ),
        (
            "/usr/share/OVMF/x64/OVMF_CODE_4M.fd",
            "/usr/share/OVMF/x64/OVMF_VARS_4M.fd",
        ),
        (
            "/usr/share/edk2/x64/OVMF_CODE.fd",
            "/usr/share/edk2/x64/OVMF_VARS.fd",
        ),
        (
            "/usr/share/edk2/x64/OVMF_CODE.4m.fd",
            "/usr/share/edk2/x64/OVMF_VARS.4m.fd",
        ),
    ];
    for (code, vars) in candidates {
        if Path::new(code).exists() && Path::new(vars).exists() {
            return Some((PathBuf::from(code), PathBuf::from(vars)));
        }
    }
    None
}
