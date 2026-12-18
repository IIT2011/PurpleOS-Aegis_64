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

fn devos_root(args: &Args) -> CliResult<PathBuf> {
    let root = sdk_root()
        .ok_or_else(|| CliError::environment("SDK root not found (set AEGIS_SDK_ROOT)"))?;
    if args.dry_run {
        // Dry-run must not copy anything: just report where devos is.
        return crate::cli::find_devos_source(&root).ok_or_else(|| {
            CliError::environment(format!(
                "dev OS copy (devos/) not found: searched {} and common checkout locations \
                 (see `aegis doctor`)",
                root.join("devos").display()
            ))
        });
    }
    // Real runs write into devos (devapps/, registry, keys, target/,
    // build outputs): resolve to a writable copy — in place for a
    // checkout, fresh cache copy for a read-only AppImage mount.
    crate::cli::ensure_writable_devos(&root)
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
    if hex_modulus.is_empty()
        || hex_modulus.len() % 2 != 0
        || !hex_modulus.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(CliError::new(
            "bad modulus hex (expected an even-length hex string)",
        ));
    }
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

fn regenerate_embedded_registry(
    devos: &Path,
    preinstalled_ids: &std::collections::HashSet<String>,
) -> CliResult<Vec<String>> {
    let apps_dir = devos.join("devapps");
    let mut bundles: Vec<(String, PathBuf)> = Vec::new();
    if apps_dir.is_dir() {
        for entry in std::fs::read_dir(&apps_dir).map_err(|e| CliError::new(e.to_string()))? {
            let entry = entry.map_err(|e| CliError::new(e.to_string()))?;
            let path = entry.path();
            if path.extension().map_or(false, |e| e == "apapplication") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    // The id is embedded verbatim in generated Rust
                    // (include_bytes! path + tuple key): only canonical ids
                    // may reach code generation.
                    if manifest::validate_id(stem).is_ok() {
                        bundles.push((stem.to_string(), path));
                    } else {
                        println!(
                            "note: ignoring devapps entry {:?} (not a canonical app id)",
                            path.file_name().unwrap_or_default()
                        );
                    }
                }
            }
        }
    }
    bundles.sort();
    let mut text = String::from("//! GENERATED by `aegis compile` — do not edit by hand.\n\npub static DEV_APPS: &[(&str, &[u8], bool)] = &[\n");
    for (id, _) in &bundles {
        let pre = preinstalled_ids.contains(id);
        text.push_str(&format!(
            "    ({id:?}, include_bytes!(\"../../devapps/{id}.apapplication\"), {pre}),\n"
        ));
    }
    text.push_str("];\n");
    let out = devos.join("src/kernel/dev_apps_generated.rs");
    std::fs::write(&out, text).map_err(|e| CliError::new(e.to_string()))?;
    Ok(bundles.into_iter().map(|(id, _)| id).collect())
}

/// Build an app's ELF and assemble its dev bundle. `main_app` gates
/// the user-facing options (--skip-app-build/--elf/--features/
/// --resources/--key/--dev-key); auxiliary bundles (terminal) always
/// build fresh and assemble unsigned.
fn build_and_assemble(
    app_dir: &Path,
    args: &Args,
    main_app: bool,
) -> CliResult<(String, Vec<u8>)> {
    let manifest = manifest::load(&app_dir.join("app.toml"))?;
    // The id becomes a file name under devos/devapps and is embedded in
    // generated Rust: reject traversal/injection before any path use.
    manifest::validate_id(&manifest.id).map_err(|e| CliError::usage(e))?;
    if !(main_app && args.has("skip-app-build")) {
        let mut plan = crate::build_cmd::plan(app_dir, "x86_64-unknown-none")?;
        if main_app {
            if let Some(f) = args.get("features") {
                plan.features = f.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
        }
        let mut cmd = crate::build_cmd::command(&plan);
        println!("building app {} …", app_dir.display());
        run_checked(&mut cmd, "cargo build (app)")?;
    }
    let elf_path = match if main_app { args.get("elf") } else { None } {
        Some(p) => PathBuf::from(p),
        None => {
            let binary_name = manifest.binary_name()?;
            crate::build_cmd::locate_elf(app_dir, &binary_name, "x86_64-unknown-none", true)
                .ok_or_else(|| {
                    CliError::new(format!(
                        "built ELF '{binary_name}' not found (searched cargo target_directory, {} and workspace ancestors) — did the build output go elsewhere? pass --elf <path>",
                        app_dir.display()
                    ))
                })?
        }
    };
    let elf = std::fs::read(&elf_path).map_err(|e| {
        CliError::new(format!(
            "read {}: {e} (run `aegis build` first)",
            elf_path.display()
        ))
    })?;
    let stack = manifest.stack_or_default();
    let apexec_bytes = apexec::elf_to_apexec_v1(&elf, stack)?;
    let resources = if main_app {
        match args.get("resources") {
            Some(p) => std::fs::read(p).map_err(|e| CliError::new(format!("read {p}: {e}")))?,
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    // Bundle text fields are fixed-size (id 32B, name 32B, version 16B,
    // author 32B, description 64B incl. NUL). Manifests in the wild
    // exceed them (terminal's description is 91 chars) — truncate on
    // a char boundary like the canonical packer instead of failing
    // the whole compile with "malformed bundle".
    let desc_owned = manifest::truncate_field(
        if manifest.description.is_empty() {
            &manifest.name
        } else {
            &manifest.description
        },
        63,
    );
    let id_owned = manifest::truncate_field(&manifest.id, 31);
    let name_owned = manifest::truncate_field(&manifest.name, 31);
    let version_owned = manifest::truncate_field(&manifest.version, 15);
    let author_owned = manifest::truncate_field(&manifest.author, 31);
    let fields = ManifestFields {
        id: &id_owned,
        name: &name_owned,
        version_label: &version_owned,
        author_label: &author_owned,
        description: &desc_owned,
        capabilities: manifest.caps()?,
        priority: manifest.priority,
        width: manifest.width,
        height: manifest.height,
    };
    let signing: Option<SigningKey> = if main_app && args.has("dev-key") {
        let mut rng = rand_core::OsRng;
        Some(SigningKey::generate(&mut rng))
    } else if main_app {
        match args.get("key") {
            Some(seed_path) => {
                let seed_bytes = std::fs::read(seed_path)
                    .map_err(|e| CliError::new(format!("read {seed_path}: {e}")))?;
                let seed: [u8; 32] = seed_bytes
                    .try_into()
                    .map_err(|_| CliError::new("signing seed must be 32 bytes"))?;
                Some(SigningKey::from_bytes(&seed))
            }
            None => None,
        }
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
    Ok((manifest.id.clone(), bundle))
}

/// Locate the terminal app source (the one always-preinstalled app):
/// $PURPLE_APPS_DIR, SDK-root ancestors, then $HOME checkouts.
fn find_terminal_app(sdk_root: &Path) -> Option<PathBuf> {
    fn valid(p: &PathBuf) -> bool {
        p.join("app.toml").exists()
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    // The apps-repo dir is `purple-terminal` (bundle id "terminal");
    // accept a plain `terminal` dir too (template-generated layouts).
    let mut push_both = |base: PathBuf| {
        candidates.push(base.join("purple-terminal"));
        candidates.push(base.join("terminal"));
    };
    if let Ok(d) = std::env::var("PURPLE_APPS_DIR") {
        if !d.is_empty() {
            push_both(PathBuf::from(&d));
        }
    }
    for anc in sdk_root.ancestors() {
        push_both(anc.join("Aegis_Purple-Applications/applications"));
        push_both(anc.join("../Aegis_Purple-Applications/applications"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors().take(4) {
            push_both(anc.join("Aegis_Purple-Applications/applications"));
            push_both(anc.join("../Aegis_Purple-Applications/applications"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        push_both(home.join("Aegis_Purple-Applications/applications"));
        push_both(home.join("Projects/Aegis_Purple-Applications/applications"));
        if let Ok(read) = std::fs::read_dir(home.join("Projects")) {
            for entry in read.flatten() {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                if let Some(parent) = entry.path().parent() {
                    push_both(parent.join("Aegis_Purple-Applications/applications"));
                }
            }
        }
    }
    candidates.into_iter().find(|p| valid(p))
}

pub fn run(args: &Args) -> CliResult<()> {
    if args.has("embed") && args.has("zyrix-stage") {
        return Err(CliError::usage(
            "--embed and --zyrix-stage are mutually exclusive (default: staged for `zyrix install`)",
        ));
    }
    let embed_main = args.has("embed");
    let app_dir = PathBuf::from(args.get("app").unwrap_or("."));
    let devos = devos_root(args)?;
    let root = sdk_root()
        .ok_or_else(|| CliError::environment("SDK root not found (set AEGIS_SDK_ROOT)"))?;
    let manifest = manifest::load(&app_dir.join("app.toml"))?;
    manifest::validate_id(&manifest.id).map_err(|e| CliError::usage(e))?;
    let app_id = manifest.id.clone();
    if args.dry_run {
        let _ = crate::build_cmd::plan(&app_dir, "x86_64-unknown-none")?;
        println!(
            "dry-run: build app {app_id} in {} then stage into devos (terminal preinstalled) and rebuild dev image",
            app_dir.display()
        );
        return Ok(());
    }
    let (_mid, bundle) = build_and_assemble(&app_dir, args, true)?;

    // Bundles to bake into the image: the compiled app (staged by
    // default; preinstalled only with --embed) plus terminal, which is
    // ALWAYS the one preinstalled app in every dev build.
    let mut bundles: Vec<(String, Vec<u8>, bool)> =
        vec![(app_id.clone(), bundle, embed_main || app_id == "terminal")];
    if app_id != "terminal" {
        match find_terminal_app(&root) {
            Some(term_dir) => {
                println!("baking preinstalled terminal from {} …", term_dir.display());
                let (tid, tbundle) = build_and_assemble(&term_dir, args, false)?;
                if tid == "terminal" {
                    bundles.push((tid, tbundle, true));
                } else {
                    println!("note: terminal candidate manifest id is {tid:?}, not baking it as preinstalled");
                }
            }
            None => {
                println!("note: terminal app not found (looked in sibling Aegis_Purple-Applications) — dev image will have no preinstalled app");
            }
        }
    }

    // 4. Stage bundles into devos + regenerate registry.
    let apps_dir = devos.join("devapps");
    std::fs::create_dir_all(&apps_dir).map_err(|e| CliError::new(e.to_string()))?;
    let mut preinstalled_ids = std::collections::HashSet::new();
    for (id, bytes, pre) in &bundles {
        let embedded_path = apps_dir.join(format!("{id}.apapplication"));
        std::fs::write(&embedded_path, bytes)
            .map_err(|e| CliError::new(format!("write {}: {e}", embedded_path.display())))?;
        println!(
            "embedded {} ({} bytes, sha256 {}) into dev OS{}",
            embedded_path.display(),
            bytes.len(),
            sha256_hex(bytes),
            if *pre { " [preinstalled]" } else { " [staged]" }
        );
        if *pre {
            preinstalled_ids.insert(id.clone());
        }
    }
    let embedded_ids = regenerate_embedded_registry(&devos, &preinstalled_ids)?;
    if embed_main && app_id != "terminal" {
        println!("mode: --embed (pre-installed: registered at boot, launchable immediately)");
    } else if app_id != "terminal" {
        println!("mode: staged (NOT pre-installed — in the dev OS shell: `zyrix install {app_id}` then `launch {app_id}`; terminal is preinstalled)");
    }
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
    disk.arg(devos.join("build/mkaegisfs_disk"))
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
    run_checked(&mut disk, "mkaegisfs_disk (dev system image)")?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_marks_only_preinstalled_ids() {
        let base = std::env::temp_dir().join(format!("aegis-registry-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let devos = base.join("devos");
        std::fs::create_dir_all(devos.join("devapps")).unwrap();
        std::fs::create_dir_all(devos.join("src/kernel")).unwrap();
        std::fs::write(devos.join("devapps/terminal.apapplication"), b"t").unwrap();
        std::fs::write(devos.join("devapps/purple.files.apapplication"), b"p").unwrap();
        let mut pre = std::collections::HashSet::new();
        pre.insert("terminal".to_string());
        let ids = regenerate_embedded_registry(&devos, &pre).unwrap();
        assert_eq!(ids, vec!["purple.files".to_string(), "terminal".to_string()]);
        let text = std::fs::read_to_string(devos.join("src/kernel/dev_apps_generated.rs")).unwrap();
        assert!(text.contains("(\"terminal\", include_bytes!(\"../../devapps/terminal.apapplication\"), true)"), "{text}");
        assert!(text.contains("(\"purple.files\", include_bytes!(\"../../devapps/purple.files.apapplication\"), false)"), "{text}");
        assert!(text.contains("&[(&str, &[u8], bool)]"), "{text}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Copy OVMF vars into a private temp file created with O_EXCL, so a
/// pre-existing (possibly symlinked) path cannot redirect the write.
fn copy_ovmf_vars(src: &Path) -> CliResult<PathBuf> {
    let dir = std::env::temp_dir();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut source = std::fs::File::open(src)
        .map_err(|e| CliError::new(format!("open OVMF vars {}: {e}", src.display())))?;
    for attempt in 0..64 {
        let candidate = dir.join(format!(
            "aegis-devos-ovmf-vars-{}-{nonce}-{attempt}.fd",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut dest) => {
                if let Err(e) = std::io::copy(&mut source, &mut dest) {
                    drop(dest);
                    let _ = std::fs::remove_file(&candidate);
                    return Err(CliError::new(format!("copy OVMF vars: {e}")));
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(CliError::new(format!(
                    "create OVMF vars copy {}: {e}",
                    candidate.display()
                )))
            }
        }
    }
    Err(CliError::new("could not create a unique OVMF vars copy"))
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
    let vars_copy = copy_ovmf_vars(&vars_src)?;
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
    let status = cmd.status();
    let _ = std::fs::remove_file(&vars_copy);
    let status = status.map_err(|e| CliError::new(format!("run qemu-system-x86_64: {e}")))?;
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
