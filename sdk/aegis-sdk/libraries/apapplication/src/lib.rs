//! `.apapplication` (APAPP200) bundle parsing and verification.
//!
//! This crate mirrors the canonical format implemented by the Purple OS
//! kernel (`src/kernel/apapplication.rs` in PurpleOS-Aegis_64) and specified
//! in `docs/APAPPLICATION_SPECIFICATION.md` there. It deliberately does not
//! introduce a competing representation: no directory bundle, no TOML
//! manifest inside the package, no archive container. The on-disk bundle is
//! a fixed 336-byte manifest followed by contiguous executable, resources,
//! and metadata sections, Ed25519-signed over domain || manifest[0..272] ||
//! zeroes(64) || payload[336..].
//!
//! Verification here is a *mirror* for host-side tooling and tests. The
//! authoritative check at launch/install time remains the kernel's
//! AegisDetect path (`aegis_detect::verify_application`), which also binds
//! the Creator-signed trust policy (capability/priority ceilings per app id
//! and publisher key). A successful check with this crate is not, by itself,
//! a trust grant.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use sha2::{Digest, Sha256};

pub const MANIFEST_SIZE: usize = 336;
pub const MAGIC: &[u8; 8] = b"APAPP200";
pub const FORMAT_VERSION: u32 = 2;
/// Domain prefix of the signed message (spec section 2).
pub const SIGNING_DOMAIN: &[u8] = b"PurpleOS/APAPPLICATION/v2\0";
/// Largest bundle the PurpleFS v2 volume can address (kernel constant).
pub const MAX_BUNDLE_BYTES: usize = 128 * 1024 * 1024;

/// Capability bits as defined by the bundle specification.
///
/// Note on bit `0x04`: the bundle specification table names it `STORAGE`,
/// while the GUI runtime header (`sdk/gui/purple_gui.h`) names the same bit
/// `SHELL`. Both refer to the same manifest bit; the kernel's effective
/// grantable envelope today is caps ⊆ 0x07 (CONSOLE|GUI|0x04) with priority
/// ≤ 2, enforced by the Creator-signed trust policy, not by this parser.
/// [`CAP_SHELL_OR_STORAGE`] records the shared bit without picking a winner;
/// reconciling the two names is a kernel-side documentation decision.
pub const CAP_CONSOLE: u32 = 0x01;
pub const CAP_GUI: u32 = 0x02;
pub const CAP_SHELL_OR_STORAGE: u32 = 0x04;
pub const CAP_NETWORK: u32 = 0x08;
pub const CAP_SYSADMIN: u32 = 0x10;
/// Bits the version-2 parser accepts at all (kernel `CAPABILITIES` mask).
pub const CAP_PARSE_MASK: u32 = 0x1f;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Bundle exceeds the caller-supplied size limit.
    TooLarge,
    /// Magic or format version is not APAPP200 v2.
    Unsupported,
    /// Structural violation: bad text field, bad section layout, trailing
    /// bytes, overflow, invalid geometry/priority/id.
    Format,
    /// Requested capabilities use bits outside the parse mask.
    Policy,
    /// Ed25519 verification failed, or the key id does not match the key.
    Signature,
}

impl Error {
    pub fn as_str(&self) -> &'static str {
        match self {
            Error::TooLarge => "bundle exceeds size limit",
            Error::Unsupported => "unsupported bundle magic or version",
            Error::Format => "malformed bundle",
            Error::Policy => "capabilities outside the accepted mask",
            Error::Signature => "signature verification failed",
        }
    }
}

/// A parsed, structurally valid bundle borrowing from the input bytes.
pub struct Bundle<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub version_label: &'a str,
    pub author_label: &'a str,
    pub description: &'a str,
    pub capabilities: u32,
    pub priority: u32,
    pub width: u32,
    pub height: u32,
    pub executable: &'a [u8],
    pub resources: &'a [u8],
    pub metadata: &'a [u8],
    pub key_id: &'a [u8; 32],
    pub signature: &'a [u8; 64],
}

fn text_field(bytes: &[u8]) -> Result<&str, Error> {
    let end = bytes.iter().position(|&b| b == 0).ok_or(Error::Format)?;
    let value = core::str::from_utf8(&bytes[..end]).map_err(|_| Error::Format)?;
    if bytes[end..].iter().any(|&b| b != 0) || value.chars().any(char::is_control) {
        return Err(Error::Format);
    }
    Ok(value)
}

/// Canonical app id rule from the kernel: one or more lowercase ASCII
/// alphanumeric segments separated by single dots.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn word(header: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap())
}

impl<'a> Bundle<'a> {
    /// Parse with the same rules as the kernel parser. `max_surface` is the
    /// largest initial client size the caller will accept for GUI apps.
    pub fn parse(
        bytes: &'a [u8],
        size_limit: usize,
        max_surface: (u32, u32),
    ) -> Result<Self, Error> {
        if bytes.len() > size_limit {
            return Err(Error::TooLarge);
        }
        let header = bytes.get(..MANIFEST_SIZE).ok_or(Error::Format)?;
        if &header[..8] != MAGIC || word(header, 8) != FORMAT_VERSION {
            return Err(Error::Unsupported);
        }
        if word(header, 12) as usize != MANIFEST_SIZE
            || word(header, 0xe0) != 0
            || word(header, 0xe4) != 0
        {
            return Err(Error::Format);
        }
        let id = text_field(&header[0x10..0x30])?;
        let name = text_field(&header[0x30..0x50])?;
        let version_label = text_field(&header[0x50..0x60])?;
        let author_label = text_field(&header[0x60..0x80])?;
        let description = text_field(&header[0x80..0xc0])?;
        let capabilities = word(header, 0xc0);
        let priority = word(header, 0xc4);
        let width = word(header, 0xc8);
        let height = word(header, 0xcc);
        let valid_geometry = if capabilities & CAP_GUI != 0 {
            width > 0 && height > 0 && width <= max_surface.0 && height <= max_surface.1
        } else {
            width == 0 && height == 0
        };
        if !valid_id(id)
            || name.is_empty()
            || version_label.is_empty()
            || !(1..=3).contains(&priority)
            || !valid_geometry
        {
            return Err(Error::Format);
        }
        if capabilities & !CAP_PARSE_MASK != 0 {
            return Err(Error::Policy);
        }
        let mut cursor = MANIFEST_SIZE;
        let mut section = |index: usize| -> Result<&'a [u8], Error> {
            let offset = word(header, index) as usize;
            let size = word(header, index + 4) as usize;
            if offset == 0 && size == 0 {
                return Ok(&[][..]);
            }
            if offset != cursor || size == 0 {
                return Err(Error::Format);
            }
            let end = offset.checked_add(size).ok_or(Error::Format)?;
            let data = bytes.get(offset..end).ok_or(Error::Format)?;
            cursor = end;
            Ok(data)
        };
        let executable = section(0xd0)?;
        let resources = section(0xd8)?;
        let metadata = section(0xe8)?;
        if executable.is_empty() || cursor != bytes.len() {
            return Err(Error::Format);
        }
        Ok(Self {
            id,
            name,
            version_label,
            author_label,
            description,
            capabilities,
            priority,
            width,
            height,
            executable,
            resources,
            metadata,
            key_id: header[0xf0..0x110].try_into().unwrap(),
            signature: header[0x110..0x150].try_into().unwrap(),
        })
    }
}

/// Signer key id: SHA-256 of the raw 32-byte Ed25519 public key.
pub fn key_id_for_pubkey(pubkey: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(pubkey);
    hasher.finalize().into()
}

/// Build the exact signed message for a bundle (spec section 2):
/// domain || manifest[0..272] || 64 zero bytes || payload[336..].
pub fn signed_message(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    if bytes.len() < MANIFEST_SIZE {
        return Err(Error::Format);
    }
    let mut out =
        Vec::with_capacity(SIGNING_DOMAIN.len() + 272 + 64 + (bytes.len() - MANIFEST_SIZE));
    out.extend_from_slice(SIGNING_DOMAIN);
    out.extend_from_slice(&bytes[..272]);
    out.extend_from_slice(&[0u8; 64]);
    out.extend_from_slice(&bytes[MANIFEST_SIZE..]);
    Ok(out)
}

/// Cryptographic check only: key-id binding plus Ed25519 `verify_strict`
/// over [`signed_message`]. Capability/priority policy ceilings (the
/// Creator-signed trust policy) are evaluated by the kernel/`AegisDetect`
/// at install and launch time and are intentionally not decided here.
pub fn verify_signature(bytes: &[u8], pubkey: &[u8; 32]) -> Result<(), Error> {
    let bundle = Bundle::parse(bytes, MAX_BUNDLE_BYTES, (u32::MAX, u32::MAX))?;
    if bundle.key_id != &key_id_for_pubkey(pubkey) {
        return Err(Error::Signature);
    }
    let message = signed_message(bytes)?;
    let verifying =
        ed25519_dalek::VerifyingKey::from_bytes(pubkey).map_err(|_| Error::Signature)?;
    let signature = ed25519_dalek::Signature::from_bytes(bundle.signature);
    verifying
        .verify_strict(&message, &signature)
        .map_err(|_| Error::Signature)
}

/// True when every requested capability bit is inside `ceiling`
/// (a trust-policy capability ceiling, hex in `APTRUST1` lines).
pub fn within_ceiling(requested: u32, ceiling: u32) -> bool {
    requested & !ceiling == 0
}

/// Fields needed to assemble a bundle. Text capacities (including the
/// terminating NUL) follow the specification table.
#[derive(Clone, Debug)]
pub struct ManifestFields<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub version_label: &'a str,
    pub author_label: &'a str,
    pub description: &'a str,
    pub capabilities: u32,
    pub priority: u32,
    pub width: u32,
    pub height: u32,
}

fn put_text(dst: &mut [u8], value: &str) -> Result<(), Error> {
    let raw = value.as_bytes();
    if raw.len() >= dst.len() || value.chars().any(char::is_control) {
        return Err(Error::Format);
    }
    dst[..raw.len()].copy_from_slice(raw);
    Ok(())
}

/// Assemble a complete bundle from fields, sections, key id, and a
/// signature produced over [`signed_message`] of the result with the
/// signature field zeroed. This is the exact construction the kernel
/// verifies; producing a signature is the caller's job (host tooling).
pub fn assemble(
    fields: &ManifestFields,
    executable: &[u8],
    resources: &[u8],
    metadata: &[u8],
    key_id: &[u8; 32],
    signature: &[u8; 64],
) -> Result<Vec<u8>, Error> {
    if executable.is_empty() {
        return Err(Error::Format);
    }
    let mut out = vec![0u8; MANIFEST_SIZE];
    out[0..8].copy_from_slice(MAGIC);
    out[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    out[12..16].copy_from_slice(&(MANIFEST_SIZE as u32).to_le_bytes());
    put_text(&mut out[0x10..0x30], fields.id)?;
    put_text(&mut out[0x30..0x50], fields.name)?;
    put_text(&mut out[0x50..0x60], fields.version_label)?;
    put_text(&mut out[0x60..0x80], fields.author_label)?;
    put_text(&mut out[0x80..0xc0], fields.description)?;
    out[0xc0..0xc4].copy_from_slice(&fields.capabilities.to_le_bytes());
    out[0xc4..0xc8].copy_from_slice(&fields.priority.to_le_bytes());
    out[0xc8..0xcc].copy_from_slice(&fields.width.to_le_bytes());
    out[0xcc..0xd0].copy_from_slice(&fields.height.to_le_bytes());
    let mut cursor = MANIFEST_SIZE as u32;
    let mut put_section = |offset_field: usize, data: &[u8]| {
        if !data.is_empty() {
            out[offset_field..offset_field + 4].copy_from_slice(&cursor.to_le_bytes());
            out[offset_field + 4..offset_field + 8]
                .copy_from_slice(&(data.len() as u32).to_le_bytes());
            cursor += data.len() as u32;
        }
    };
    put_section(0xd0, executable);
    put_section(0xd8, resources);
    put_section(0xe8, metadata);
    out[0xf0..0x110].copy_from_slice(key_id);
    out[0x110..0x150].copy_from_slice(signature);
    out.extend_from_slice(executable);
    out.extend_from_slice(resources);
    out.extend_from_slice(metadata);
    if out.len() > MAX_BUNDLE_BYTES {
        return Err(Error::TooLarge);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> ManifestFields<'static> {
        ManifestFields {
            id: "purple.files",
            name: "Purple Files",
            version_label: "1.0.0",
            author_label: "Purple OS",
            description: "Native file explorer",
            capabilities: CAP_GUI | CAP_CONSOLE | CAP_SHELL_OR_STORAGE,
            priority: 2,
            width: 800,
            height: 520,
        }
    }

    fn sample_bundle() -> Vec<u8> {
        assemble(
            &fields(),
            b"APEXEC-PAYLOAD",
            b"font-bytes",
            b"meta",
            &[7u8; 32],
            &[9u8; 64],
        )
        .unwrap()
    }

    #[test]
    fn parses_valid_bundle() {
        let bytes = sample_bundle();
        let bundle = Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).unwrap();
        assert_eq!(bundle.id, "purple.files");
        assert_eq!(bundle.version_label, "1.0.0");
        assert_eq!(bundle.executable, b"APEXEC-PAYLOAD");
        assert_eq!(bundle.resources, b"font-bytes");
        assert_eq!(bundle.metadata, b"meta");
        assert_eq!(bundle.key_id, &[7u8; 32]);
    }

    #[test]
    fn rejects_wrong_magic_and_version() {
        let mut bytes = sample_bundle();
        bytes[0] = b'X';
        assert_eq!(
            Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).err(),
            Some(Error::Unsupported)
        );
        let mut bytes = sample_bundle();
        bytes[8] = 1;
        assert_eq!(
            Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).err(),
            Some(Error::Unsupported)
        );
    }

    #[test]
    fn rejects_trailing_bytes_and_gaps() {
        let mut bytes = sample_bundle();
        bytes.push(0);
        assert_eq!(
            Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).err(),
            Some(Error::Format)
        );
        let mut bytes = sample_bundle();
        // Corrupt the resources offset so sections are no longer contiguous.
        bytes[0xd8] = bytes[0xd8].wrapping_add(1);
        assert_eq!(
            Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).err(),
            Some(Error::Format)
        );
    }

    #[test]
    fn rejects_unknown_capability_bits_as_policy() {
        let mut f = fields();
        f.capabilities = 0x20;
        // No GUI bit: geometry must be zero or the (kernel-identical)
        // geometry check fires before the capability-mask check.
        f.width = 0;
        f.height = 0;
        let bytes = assemble(&f, b"exec", b"", b"", &[0u8; 32], &[0u8; 64]).unwrap();
        assert_eq!(
            Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).err(),
            Some(Error::Policy)
        );
    }

    #[test]
    fn rejects_bad_geometry_and_priority() {
        let mut f = fields();
        f.width = 0;
        let bytes = assemble(&f, b"exec", b"", b"", &[0u8; 32], &[0u8; 64]).unwrap();
        assert_eq!(
            Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).err(),
            Some(Error::Format)
        );
        let mut f = fields();
        f.priority = 4;
        let bytes = assemble(&f, b"exec", b"", b"", &[0u8; 32], &[0u8; 64]).unwrap();
        assert_eq!(
            Bundle::parse(&bytes, MAX_BUNDLE_BYTES, (4096, 4096)).err(),
            Some(Error::Format)
        );
    }

    #[test]
    fn id_rule_matches_kernel() {
        assert!(valid_id("purple.files"));
        assert!(valid_id("terminal"));
        assert!(valid_id("a1.b2"));
        assert!(!valid_id("Purple.Files"));
        assert!(!valid_id(".purple"));
        assert!(!valid_id("purple..files"));
        assert!(!valid_id("purple-files"));
        assert!(!valid_id(""));
    }

    #[test]
    fn signed_message_layout_matches_spec() {
        let bytes = sample_bundle();
        let message = signed_message(&bytes).unwrap();
        assert_eq!(
            message.len(),
            SIGNING_DOMAIN.len() + 272 + 64 + bytes.len() - 336
        );
        assert_eq!(&message[..SIGNING_DOMAIN.len()], SIGNING_DOMAIN);
        let sig_region = &message[SIGNING_DOMAIN.len() + 272..SIGNING_DOMAIN.len() + 272 + 64];
        assert!(sig_region.iter().all(|&b| b == 0));
        assert_eq!(&message[message.len() - 4..], b"meta");
    }

    #[test]
    fn verify_rejects_wrong_key_and_tampering() {
        let bytes = sample_bundle();
        // Zero-ish signature over the sample key id must not verify.
        assert_eq!(
            verify_signature(&bytes, &[3u8; 32]).err(),
            Some(Error::Signature)
        );
        let mut tampered = sample_bundle();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert_eq!(
            verify_signature(&tampered, &[3u8; 32]).err(),
            Some(Error::Signature)
        );
    }

    #[test]
    fn ceiling_check() {
        assert!(within_ceiling(0x07, 0x07));
        assert!(!within_ceiling(0x17, 0x07));
        assert!(within_ceiling(0x02, 0x06));
    }
}
