//! `aegis package`: produce a signed `.apapplication` bundle.
//!
//! Two honest paths:
//! - `--apexec <APEXEC>`: assemble + Ed25519-sign here (seed-file key, or
//!   `--dev-key` for a clearly-labelled development key).
//! - `--elf <ELF> --key-pem <PEM>` with `$PURPLE_OS_ROOT`: delegate to the
//!   kernel's canonical `package_gui_app.py` (ELF→APEXEC conversion +
//!   signing). The SDK never reimplements that conversion.
//!
//! The result is always re-validated with the `apapplication` parser.

use crate::cli::{hex, kernel_root, sha256_hex, Args, CliError, CliResult, EXIT_UNSUPPORTED};
use crate::manifest;
use apapplication::{assemble, key_id_for_pubkey, signed_message, ManifestFields};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn run(args: &Args) -> CliResult<()> {
    let dir = PathBuf::from(args.get("app").unwrap_or("."));
    let manifest = manifest::load(&dir.join("app.toml"))?;
    manifest::validate_id(&manifest.id).map_err(|e| CliError::usage(e))?;
    let out = PathBuf::from(
        args.get("out")
            .unwrap_or(&format!("{}.apapplication", manifest.id)),
    );
    if out.file_name().and_then(|n| n.to_str())
        != Some(format!("{}.apapplication", manifest.id).as_str())
    {
        return Err(CliError::usage(format!(
            "--out filename must be {}.apapplication",
            manifest.id
        )));
    }
    if let Some(pem) = args.get("key-pem") {
        return package_via_kernel_packer(&dir, &manifest, pem, &out, args);
    }
    let apexec_path = PathBuf::from(args.require("apexec")?);
    let executable = std::fs::read(&apexec_path)
        .map_err(|e| CliError::new(format!("read {}: {e}", apexec_path.display())))?;
    let resources = match args.get("resources") {
        Some(p) => std::fs::read(p).map_err(|e| CliError::new(format!("read {p}: {e}")))?,
        None => Vec::new(),
    };
    let metadata = match args.get("metadata") {
        Some(p) => std::fs::read(p).map_err(|e| CliError::new(format!("read {p}: {e}")))?,
        None => Vec::new(),
    };
    let (signing, dev_key) = signing_key(args)?;
    let verifying = VerifyingKey::from(&signing);
    let key_id = key_id_for_pubkey(&verifying.to_bytes());
    // Fixed-size bundle fields: truncate on a char boundary exactly like
    // the compile (dev OS) path and the canonical packer.
    let id_field = manifest::truncate_field(&manifest.id, 31);
    let name_field = manifest::truncate_field(&manifest.name, 31);
    let version_field = manifest::truncate_field(&manifest.version, 15);
    let author_field = manifest::truncate_field(&manifest.author, 31);
    let description_field = manifest::truncate_field(
        if manifest.description.is_empty() {
            &manifest.name
        } else {
            &manifest.description
        },
        63,
    );
    let fields = ManifestFields {
        id: &id_field,
        name: &name_field,
        version_label: &version_field,
        author_label: &author_field,
        description: &description_field,
        capabilities: manifest.caps()?,
        priority: manifest.priority,
        width: manifest.width,
        height: manifest.height,
    };
    if args.dry_run {
        println!(
            "dry-run: pack {} from {} (caps 0x{:x}, priority {}, signer {})",
            out.display(),
            apexec_path.display(),
            fields.capabilities,
            fields.priority,
            if dev_key {
                "DEVELOPMENT key"
            } else {
                "supplied seed"
            }
        );
        return Ok(());
    }
    let unsigned = assemble(
        &fields,
        &executable,
        &resources,
        &metadata,
        &key_id,
        &[0u8; 64],
    )
    .map_err(|e| CliError::new(e.as_str().to_string()))?;
    let message = signed_message(&unsigned).map_err(|e| CliError::new(e.as_str().to_string()))?;
    let signature = signing.sign(&message);
    let bundle = assemble(
        &fields,
        &executable,
        &resources,
        &metadata,
        &key_id,
        &signature.to_bytes(),
    )
    .map_err(|e| CliError::new(e.as_str().to_string()))?;
    apapplication::Bundle::parse(&bundle, apapplication::MAX_BUNDLE_BYTES, (16384, 16384))
        .map_err(|e| {
            CliError::new(format!(
                "internal: packed bundle does not re-parse: {}",
                e.as_str()
            ))
        })?;
    apapplication::verify_signature(&bundle, &verifying.to_bytes()).map_err(|e| {
        CliError::new(format!(
            "internal: packed bundle does not self-verify: {}",
            e.as_str()
        ))
    })?;
    std::fs::write(&out, &bundle)
        .map_err(|e| CliError::new(format!("write {}: {e}", out.display())))?;
    if args.json {
        println!(
            "{{\"bundle\":\"{}\",\"sha256\":\"{}\",\"key_id\":\"{}\",\"dev_key\":{}}}",
            out.display(),
            sha256_hex(&bundle),
            hex(&key_id),
            dev_key
        );
    } else {
        println!("packed {}", out.display());
        println!("sha256 {}", sha256_hex(&bundle));
        println!("key-id {}", hex(&key_id));
        if dev_key {
            println!("WARNING: signed with a DEVELOPMENT key — not loadable under production trust policy; never use for stable");
        }
    }
    Ok(())
}

fn signing_key(args: &Args) -> CliResult<(SigningKey, bool)> {
    if args.has("dev-key") {
        let mut rng = rand_core::OsRng;
        return Ok((SigningKey::generate(&mut rng), true));
    }
    let seed_path = args.require("key")?;
    let bytes =
        std::fs::read(&seed_path).map_err(|e| CliError::new(format!("read {seed_path}: {e}")))?;
    let seed: [u8; 32] = bytes
        .try_into()
        .map_err(|_| CliError::new("signing seed must be exactly 32 bytes"))?;
    Ok((SigningKey::from_bytes(&seed), false))
}

fn package_via_kernel_packer(
    dir: &Path,
    manifest: &manifest::AppToml,
    pem: &str,
    out: &Path,
    args: &Args,
) -> CliResult<()> {
    let Some(kernel) = kernel_root() else {
        return Err(CliError { message: "canonical packer unavailable: set PURPLE_OS_ROOT to a PurpleOS-Aegis_64 checkout (scripts/package_gui_app.py), or use --apexec".into(), code: EXIT_UNSUPPORTED });
    };
    let elf = match args.get("elf") {
        Some(p) => PathBuf::from(p),
        None => dir
            .join("target/x86_64-unknown-none/release")
            .join(manifest.binary_name()?),
    };
    let mut cmd = Command::new("python3");
    cmd.arg(kernel.join("scripts/package_gui_app.py"))
        .arg("pack")
        .arg(&elf)
        .arg(out)
        .args([
            "--id",
            &manifest.id,
            "--name",
            &manifest.name,
            "--version",
            &manifest.version,
            "--author",
            &manifest.author,
            "--priority",
            &manifest.priority.to_string(),
            "--width",
            &manifest.width.to_string(),
            "--height",
            &manifest.height.to_string(),
            "--stack",
            &manifest.stack_or_default().to_string(),
            "--key",
            pem,
        ]);
    if !manifest.description.is_empty() {
        cmd.args(["--description", &manifest.description]);
    }
    let caps = manifest.caps()?;
    if caps & apapplication::CAP_CONSOLE != 0 {
        cmd.arg("--console");
    }
    if caps & apapplication::CAP_SHELL_OR_STORAGE != 0 {
        cmd.arg("--shell");
    }
    if caps & apapplication::CAP_NETWORK != 0 {
        cmd.arg("--network");
    }
    if let Some(resources) = args.get("resources") {
        cmd.args(["--resources", resources]);
    }
    if args.dry_run {
        println!("dry-run: {:?}", cmd);
        let _ = dir;
        return Ok(());
    }
    let status = cmd
        .status()
        .map_err(|e| CliError::new(format!("run canonical packer: {e}")))?;
    if !status.success() {
        return Err(CliError::new(format!(
            "canonical packer failed with status {status}"
        )));
    }
    let bytes =
        std::fs::read(out).map_err(|e| CliError::new(format!("read {}: {e}", out.display())))?;
    apapplication::Bundle::parse(&bytes, apapplication::MAX_BUNDLE_BYTES, (16384, 16384))
        .map_err(|e| CliError::new(format!("packed bundle does not parse: {}", e.as_str())))?;
    println!(
        "packed {} via canonical kernel packer (sha256 {})",
        out.display(),
        sha256_hex(&bytes)
    );
    Ok(())
}
