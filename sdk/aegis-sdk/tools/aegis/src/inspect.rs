//! `aegis inspect <file>`: format-aware bundle/module inspection.

use crate::cli::{hex, sha256_hex, Args, CliResult};
use apapplication::Bundle as AppBundle;
use std::path::PathBuf;

pub fn run(args: &Args) -> CliResult<()> {
    let path = PathBuf::from(args.positional(0).ok_or_else(|| {
        crate::cli::CliError::usage("usage: aegis inspect <bundle.apapplication|module.apdrv>")
    })?);
    let bytes = std::fs::read(&path)
        .map_err(|e| crate::cli::CliError::new(format!("read {}: {e}", path.display())))?;
    if let Some(n) = args.get("hexdump") {
        let limit: usize = n.parse().unwrap_or(512);
        print_hexdump(&bytes, limit.min(bytes.len()));
        return Ok(());
    }
    if bytes.starts_with(b"APDRVGPU") {
        return inspect_gpu(&path, &bytes, args.json);
    }
    if bytes.starts_with(apapplication::MAGIC.as_slice()) {
        return inspect_app(&path, &bytes, args);
    }
    if bytes.starts_with(apdrv::MAGIC.as_slice()) {
        return inspect_driver(&path, &bytes, args.json);
    }
    Err(crate::cli::CliError::new(format!(
        "{}: unrecognized format (expected APAPP200 .apapplication or APDRV100/APDRVGPU .apdrv)",
        path.display()
    )))
}

fn inspect_app(path: &std::path::Path, bytes: &[u8], args: &Args) -> CliResult<()> {
    let bundle = AppBundle::parse(bytes, apapplication::MAX_BUNDLE_BYTES, (16384, 16384))
        .map_err(|e| crate::cli::CliError::new(format!("{}: {}", path.display(), e.as_str())))?;
    let mut verified = None;
    if let Some(pubkey_arg) = args.get("pubkey") {
        let pubkey = read_pubkey(pubkey_arg)?;
        verified = Some(apapplication::verify_signature(bytes, &pubkey).is_ok());
        if verified == Some(false) {
            return Err(crate::cli::CliError::new(
                "signature verification FAILED against supplied public key",
            ));
        }
    }
    if args.json {
        println!("{{\"format\":\"apapplication\",\"id\":\"{}\",\"name\":\"{}\",\"version\":\"{}\",\"capabilities\":\"0x{:x}\",\"priority\":{},\"size\":{}x{},\"sha256\":\"{}\",\"key_id\":\"{}\",\"signature_verified\":{}}}",
            bundle.id, bundle.name, bundle.version_label, bundle.capabilities, bundle.priority,
            bundle.width, bundle.height, sha256_hex(bytes), hex(bundle.key_id),
            verified.map(|v| v.to_string()).unwrap_or_else(|| "null".into()));
        return Ok(());
    }
    println!("format      .apapplication (APAPP200 v2)");
    println!("file        {}", path.display());
    println!("sha256      {}", sha256_hex(bytes));
    println!("id          {}", bundle.id);
    println!("name        {}", bundle.name);
    println!("version     {}", bundle.version_label);
    println!("author      {}", bundle.author_label);
    println!("description {}", bundle.description);
    println!("capabilities 0x{:x}", bundle.capabilities);
    println!("priority    {}", bundle.priority);
    println!("window      {}x{}", bundle.width, bundle.height);
    println!("key-id      {}", hex(bundle.key_id));
    println!(
        "executable  {} bytes ({}…)",
        bundle.executable.len(),
        &sha256_hex(bundle.executable)[..16.min(sha256_hex(bundle.executable).len())]
    );
    println!("resources   {} bytes", bundle.resources.len());
    println!("metadata    {} bytes", bundle.metadata.len());
    match verified {
        Some(true) => println!("signature   VALID for supplied public key"),
        _ => println!("signature   not checked (pass --pubkey <32-byte file|64-hex>)"),
    }
    println!("note        kernel AegisDetect + trust policy decide install/launch; this is offline inspection only");
    Ok(())
}

fn inspect_driver(path: &std::path::Path, bytes: &[u8], json: bool) -> CliResult<()> {
    let module = apdrv::parse(bytes).map_err(|e| {
        let hint = if e == apdrv::Error::SignatureTrailerMalformed {
            " (hint: unsigned builder output has no 512-hex trailer and is inspection-only; the kernel rejects it)"
        } else {
            ""
        };
        crate::cli::CliError::new(format!("{}: {}{}", path.display(), e.as_str(), hint))
    })?;
    print_driver(&module, path, json);
    Ok(())
}

fn inspect_gpu(path: &std::path::Path, bytes: &[u8], json: bool) -> CliResult<()> {
    let bundle = apdrv::parse_gpu_bundle(bytes)
        .map_err(|e| crate::cli::CliError::new(format!("{}: {}", path.display(), e.as_str())))?;
    if !json {
        println!("format      .apdrv GPU bundle (APDRVGPU, two members)");
        println!("file        {}", path.display());
    }
    print_driver(&bundle.intel, path, json);
    print_driver(&bundle.amd, path, json);
    Ok(())
}

fn print_driver(m: &apdrv::Module, path: &std::path::Path, json: bool) {
    if json {
        println!("{{\"format\":\"apdrv\",\"name\":\"{}\",\"description\":\"{}\",\"author\":\"{}\",\"mod_version\":\"0x{:x}\",\"abi_major\":{},\"abi_caps\":\"0x{:x}\",\"target\":\"{:04x}:{:04x}\",\"flags\":\"0x{:x}\",\"text_size\":{},\"rodata_size\":{},\"data_size\":{},\"bss_size\":{},\"imports\":{},\"relocs\":{},\"unsigned_fixture\":{}}}",
            m.name, m.description, m.author, m.mod_version, m.abi_major, m.abi_caps,
            m.target_vendor, m.target_device, m.flags, m.text_size, m.rodata_size,
            m.data_size, m.bss_size, m.import_count, m.reloc_count, m.is_unsigned_fixture());
        return;
    }
    let _ = path;
    println!("format      .apdrv (APDRV100 v3)");
    println!("name        {}", m.name);
    println!("description {}", m.description);
    println!("author      {}", m.author);
    println!("mod-version 0x{:08x}", m.mod_version);
    println!("abi         major {} caps 0x{:x}", m.abi_major, m.abi_caps);
    println!(
        "target pci  {:04x}:{:04x}",
        m.target_vendor, m.target_device
    );
    println!(
        "flags       0x{:x} (W^X {}, auto-probe {})",
        m.flags,
        if m.flags & apdrv::FLAG_ENFORCE_WX != 0 {
            "required"
        } else {
            "NOT SET"
        },
        if m.flags & apdrv::FLAG_AUTO_PROBE != 0 {
            "yes"
        } else {
            "no"
        }
    );
    println!(
        "sections    text {}B rodata {}B data {}B bss {}B",
        m.text_size, m.rodata_size, m.data_size, m.bss_size
    );
    println!(
        "entries     init {} fini {} probe {} ioctl {}",
        entry_name(m.entry_init),
        entry_name(m.entry_fini),
        entry_name(m.entry_probe),
        entry_name(m.entry_ioctl)
    );
    let imports = m.imports();
    if imports.is_empty() {
        println!("imports     (none)");
    } else {
        println!("imports:");
        for (name, _) in &imports {
            println!("  - {name}");
        }
    }
    println!("relocs      {}", m.reloc_count);
    if m.is_unsigned_fixture() {
        println!("signature   UNSIGNED FIXTURE trailer (all-zero hex) — kernel will reject; needs Creator RSA signature");
    } else if m.has_signature_trailer() {
        println!("signature   512-hex trailer present (authenticity is kernel/AegisDetect-side; not verified here)");
    }
    println!("note        structural validation mirrors kernel loader; unload/reload only via insmod semantics in-kernel");
}

fn entry_name(v: u32) -> String {
    if v == apdrv::ENTRY_ABSENT {
        "absent".to_string()
    } else {
        format!("@text+{v}")
    }
}

/// Classic hex+ASCII dump used by `aegis inspect --hexdump N`.
pub fn print_hexdump(bytes: &[u8], limit: usize) {
    for (row, chunk) in bytes[..limit].chunks(16).enumerate() {
        let hex_part: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let mut line = format!("{:08x}  {:<47}  |", row * 16, hex_part.join(" "));
        for b in chunk {
            line.push(if (0x20..0x7f).contains(b) { *b as char } else { '.' });
        }
        line.push('|');
        println!("{line}");
    }
    if limit < bytes.len() {
        println!("... ({} more bytes; raise --hexdump N)", bytes.len() - limit);
    }
}

fn read_pubkey(value: &str) -> CliResult<[u8; 32]> {
    let path = std::path::Path::new(value);
    if path.exists() {
        let bytes = std::fs::read(path)
            .map_err(|e| crate::cli::CliError::new(format!("read {value}: {e}")))?;
        return bytes
            .try_into()
            .map_err(|_| crate::cli::CliError::new("public key file must be exactly 32 bytes"));
    }
    if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = [0u8; 32];
        for (i, chunk) in value.as_bytes().chunks(2).enumerate() {
            out[i] = u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16)
                .map_err(|_| crate::cli::CliError::new("invalid hex public key"))?;
        }
        return Ok(out);
    }
    Err(crate::cli::CliError::new(
        "public key must be a 32-byte file or 64 hex characters",
    ))
}
