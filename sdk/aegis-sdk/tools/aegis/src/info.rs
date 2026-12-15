//! `aegis info` / `aegis sdk info`: SDK, target, and format facts.

use crate::cli::{json_escape, sdk_root, Args, CliResult};

pub const AEGIS_VERSION: &str = "0.1.0";

pub fn run(args: &Args) -> CliResult<()> {
    let root = sdk_root()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<not found>".to_string());
    let facts: [(&str, &str); 10] = [
        ("sdk", "Aegis64/PurpleOS SDK"),
        ("aegis-cli", AEGIS_VERSION),
        ("sdk-root", &root),
        ("target", "x86_64-unknown-none"),
        ("gui-abi", "v1 (syscalls 0x1100..0x111E)"),
        ("apapplication", "APAPP200 v2 (336-byte signed manifest)"),
        ("apdrv", "APDRV100 v3 (240-byte header, RSA-signed, CRC-32)"),
        ("driver-abi-major", "0 (legacy fixture) / 2 (current)"),
        (
            "release-channel",
            "stable (only channel; no signed bundles yet)",
        ),
        (
            "trust",
            "AegisDetect in-kernel is authoritative; SDK mirrors checks",
        ),
    ];
    if args.json {
        let items: Vec<String> = facts
            .iter()
            .map(|(k, v)| format!("\"{}\":\"{}\"", json_escape(k), json_escape(v)))
            .collect();
        println!("{{{}}}", items.join(","));
    } else {
        println!("Aegis64/PurpleOS SDK\n");
        for (k, v) in facts {
            println!("  {:18} {}", k, v);
        }
        println!("\nRun `aegis doctor` for environment diagnostics, `aegis --help` for commands.");
    }
    Ok(())
}
