//! ZMET v1: ZYRIX metadata carried in the signed `.apapplication`
//! metadata section. Canonical, bounded, deterministic binary encoding.
//! Parsing uses checked arithmetic throughout (the kernel is built with
//! overflow checks off) and hard resource caps before allocation.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use super::constraints::{ConstraintOp, VersionConstraint};
use super::error::ZyrixError;
use super::identity::{PackageId, Version};

pub const ZMET_MAGIC: &[u8; 5] = b"ZMET1";
pub const SCHEMA_V1: u16 = 1;
pub const MAX_METADATA_BYTES: usize = 64 * 1024;
pub const MAX_DEPS: usize = 32;
pub const MAX_CONFLICTS: usize = 16;
pub const MAX_REPLACES: usize = 8;
pub const MAX_LICENSE: usize = 64;
/// Bundle capabilities parse mask (`apapplication::CAPABILITIES`).
pub const CAPS_PARSE_MASK: u32 = 0x1F;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageType {
    GuiApp = 1,
    ConsoleApp = 2,
    Library = 3,
    SystemUtil = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X86_64 = 1,
    AArch64 = 2,
}

/// Advisory only. Authority for scope is policy + placement (see
/// `trust::PackageClass`), never this field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeHint {
    User = 0,
    SystemApp = 1,
    SystemCore = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Stable = 0,
    Beta = 1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub id: PackageId,
    pub constraint: VersionConstraint,
    pub optional: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdConstraint {
    pub id: PackageId,
    pub constraint: VersionConstraint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub flags: u16,
    pub pkg_id: PackageId,
    /// SHA-256 of the publisher Ed25519 public key; must equal the
    /// bundle manifest `key_id` (checked by the kernel adapter).
    pub key_id: [u8; 32],
    pub version: Version,
    pub pkg_type: PackageType,
    pub arch: Arch,
    pub apexec_abi: u32,
    pub kernel_iface_min: u32,
    pub kernel_iface_max: u32,
    /// Required capabilities. Checked against policy ceilings; metadata
    /// never grants capabilities.
    pub caps_required: u32,
    pub priority_req: u8,
    pub deps: Vec<Dependency>,
    pub conflicts: Vec<IdConstraint>,
    pub replaces: Vec<PackageId>,
    pub scope_hint: ScopeHint,
    /// Minimum PurpleFS format for ZYRIX-managed storage (4 for v4-only).
    pub min_fs_format: u8,
    pub exec_sha256: [u8; 32],
    pub license: String,
    pub channel: Channel,
    pub min_policy_epoch: u64,
}

impl Metadata {
    pub fn new(pkg_id: PackageId, key_id: [u8; 32], version: Version) -> Self {
        Self {
            flags: 0,
            pkg_id,
            key_id,
            version,
            pkg_type: PackageType::GuiApp,
            arch: Arch::X86_64,
            apexec_abi: 1,
            kernel_iface_min: 0,
            kernel_iface_max: 0,
            caps_required: 0,
            priority_req: 1,
            deps: Vec::new(),
            conflicts: Vec::new(),
            replaces: Vec::new(),
            scope_hint: ScopeHint::User,
            min_fs_format: 4,
            exec_sha256: [0u8; 32],
            license: String::new(),
            channel: Channel::Stable,
            min_policy_epoch: 0,
        }
    }

    fn validate(&self) -> Result<(), ZyrixError> {
        if self.deps.len() > MAX_DEPS
            || self.conflicts.len() > MAX_CONFLICTS
            || self.replaces.len() > MAX_REPLACES
        {
            return Err(ZyrixError::MetadataTooLarge);
        }
        if !(1..=3).contains(&self.priority_req) {
            return Err(ZyrixError::InvalidPriority);
        }
        if self.caps_required & !CAPS_PARSE_MASK != 0 {
            return Err(ZyrixError::InvalidCapabilities);
        }
        if self.license.len() > MAX_LICENSE
            || self.license.bytes().any(|b| !(0x20..=0x7E).contains(&b))
        {
            return Err(ZyrixError::InvalidLicense);
        }
        if !(2..=4).contains(&self.min_fs_format) {
            return Err(ZyrixError::Malformed("min_fs_format out of range"));
        }
        // Canonical order: strictly increasing ids in every list.
        let mut prev: Option<PackageId> = None;
        for dep in &self.deps {
            if let Some(p) = prev {
                if dep.id == p {
                    return Err(ZyrixError::DuplicateEntry);
                }
                if dep.id < p {
                    return Err(ZyrixError::UnsortedEntries);
                }
            }
            prev = Some(dep.id);
        }
        let mut prev: Option<PackageId> = None;
        for c in &self.conflicts {
            if let Some(p) = prev {
                if c.id == p {
                    return Err(ZyrixError::DuplicateEntry);
                }
                if c.id < p {
                    return Err(ZyrixError::UnsortedEntries);
                }
            }
            prev = Some(c.id);
        }
        let mut prev: Option<PackageId> = None;
        for r in &self.replaces {
            if let Some(p) = prev {
                if *r == p {
                    return Err(ZyrixError::DuplicateEntry);
                }
                if *r < p {
                    return Err(ZyrixError::UnsortedEntries);
                }
            }
            prev = Some(*r);
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, ZyrixError> {
        self.validate()?;
        let mut out: Vec<u8> = Vec::new();
        let push = |out: &mut Vec<u8>, bytes: &[u8]| -> Result<(), ZyrixError> {
            out.try_reserve_exact(bytes.len())
                .map_err(|_| ZyrixError::MetadataTooLarge)?;
            out.extend_from_slice(bytes);
            if out.len() > MAX_METADATA_BYTES {
                return Err(ZyrixError::MetadataTooLarge);
            }
            Ok(())
        };
        let push_id = |out: &mut Vec<u8>, id: &PackageId| -> Result<(), ZyrixError> {
            push(out, &[id.len() as u8])?;
            push(out, id.as_bytes())
        };
        push(&mut out, ZMET_MAGIC)?;
        push(&mut out, &SCHEMA_V1.to_le_bytes())?;
        push(&mut out, &self.flags.to_le_bytes())?;
        push_id(&mut out, &self.pkg_id)?;
        push(&mut out, &self.key_id)?;
        push(&mut out, &self.version.to_bytes())?;
        push(&mut out, &[self.pkg_type as u8, self.arch as u8])?;
        push(&mut out, &self.apexec_abi.to_le_bytes())?;
        push(&mut out, &self.kernel_iface_min.to_le_bytes())?;
        push(&mut out, &self.kernel_iface_max.to_le_bytes())?;
        push(&mut out, &self.caps_required.to_le_bytes())?;
        push(&mut out, &[self.priority_req])?;
        push(&mut out, &(self.deps.len() as u16).to_le_bytes())?;
        for dep in &self.deps {
            push_id(&mut out, &dep.id)?;
            push(&mut out, &[dep.constraint.op.to_byte()])?;
            push(&mut out, &dep.constraint.version.to_bytes())?;
            push(&mut out, &[dep.optional as u8])?;
        }
        push(&mut out, &(self.conflicts.len() as u16).to_le_bytes())?;
        for c in &self.conflicts {
            push_id(&mut out, &c.id)?;
            push(&mut out, &[c.constraint.op.to_byte()])?;
            push(&mut out, &c.constraint.version.to_bytes())?;
        }
        push(&mut out, &(self.replaces.len() as u16).to_le_bytes())?;
        for r in &self.replaces {
            push_id(&mut out, r)?;
        }
        push(&mut out, &[self.scope_hint as u8, self.min_fs_format])?;
        push(&mut out, &self.exec_sha256)?;
        push(&mut out, &(self.license.len() as u16).to_le_bytes())?;
        push(&mut out, self.license.as_bytes())?;
        push(&mut out, &[self.channel as u8])?;
        push(&mut out, &self.min_policy_epoch.to_le_bytes())?;
        if out.len() > MAX_METADATA_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ZyrixError> {
        if bytes.len() > MAX_METADATA_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        if bytes.len() < ZMET_MAGIC.len() + 4 {
            return Err(ZyrixError::MetadataTruncated);
        }
        let (body, crc_bytes) = bytes.split_at(bytes.len() - 4);
        let stored_crc = u32::from_le_bytes(crc_bytes.try_into().unwrap());
        if crc32(body) != stored_crc {
            return Err(ZyrixError::MetadataCrcMismatch);
        }
        let mut cur = Cursor {
            bytes: body,
            pos: 0,
        };
        if cur.take(ZMET_MAGIC.len())? != ZMET_MAGIC {
            return Err(ZyrixError::MetadataBadMagic);
        }
        let schema = u16::from_le_bytes(cur.take(2)?.try_into().unwrap());
        if schema != SCHEMA_V1 {
            return Err(ZyrixError::UnsupportedSchema(schema));
        }
        let flags = u16::from_le_bytes(cur.take(2)?.try_into().unwrap());
        let pkg_id = cur.package_id()?;
        let key_id: [u8; 32] = cur.take(32)?.try_into().unwrap();
        let version = Version::from_bytes(cur.take(16)?.try_into().unwrap());
        let pkg_type = match cur.u8()? {
            1 => PackageType::GuiApp,
            2 => PackageType::ConsoleApp,
            3 => PackageType::Library,
            4 => PackageType::SystemUtil,
            _ => return Err(ZyrixError::Malformed("package type")),
        };
        let arch = match cur.u8()? {
            1 => Arch::X86_64,
            2 => Arch::AArch64,
            _ => return Err(ZyrixError::Malformed("arch")),
        };
        let apexec_abi = cur.u32()?;
        let kernel_iface_min = cur.u32()?;
        let kernel_iface_max = cur.u32()?;
        let caps_required = cur.u32()?;
        let priority_req = cur.u8()?;
        let dep_count = cur.u16()? as usize;
        if dep_count > MAX_DEPS {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut deps = Vec::new();
        deps.try_reserve_exact(dep_count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..dep_count {
            let id = cur.package_id()?;
            let op = ConstraintOp::from_byte(cur.u8()?)?;
            let v = Version::from_bytes(cur.take(16)?.try_into().unwrap());
            let optional = match cur.u8()? {
                0 => false,
                1 => true,
                _ => return Err(ZyrixError::Malformed("optional flag")),
            };
            deps.push(Dependency {
                id,
                constraint: VersionConstraint { op, version: v },
                optional,
            });
        }
        let conflict_count = cur.u16()? as usize;
        if conflict_count > MAX_CONFLICTS {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut conflicts = Vec::new();
        conflicts
            .try_reserve_exact(conflict_count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..conflict_count {
            let id = cur.package_id()?;
            let op = ConstraintOp::from_byte(cur.u8()?)?;
            let v = Version::from_bytes(cur.take(16)?.try_into().unwrap());
            conflicts.push(IdConstraint {
                id,
                constraint: VersionConstraint { op, version: v },
            });
        }
        let replace_count = cur.u16()? as usize;
        if replace_count > MAX_REPLACES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut replaces = Vec::new();
        replaces
            .try_reserve_exact(replace_count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..replace_count {
            replaces.push(cur.package_id()?);
        }
        let scope_hint = match cur.u8()? {
            0 => ScopeHint::User,
            1 => ScopeHint::SystemApp,
            2 => ScopeHint::SystemCore,
            _ => return Err(ZyrixError::Malformed("scope")),
        };
        let min_fs_format = cur.u8()?;
        let exec_sha256: [u8; 32] = cur.take(32)?.try_into().unwrap();
        let license_len = cur.u16()? as usize;
        if license_len > MAX_LICENSE {
            return Err(ZyrixError::InvalidLicense);
        }
        let license_bytes = cur.take(license_len)?;
        let license = core::str::from_utf8(license_bytes)
            .map_err(|_| ZyrixError::InvalidUtf8)?
            .to_owned();
        let channel = match cur.u8()? {
            0 => Channel::Stable,
            1 => Channel::Beta,
            _ => return Err(ZyrixError::Malformed("channel")),
        };
        let min_policy_epoch = cur.u64()?;
        if cur.pos != body.len() {
            return Err(ZyrixError::TrailingBytes);
        }
        let md = Self {
            flags,
            pkg_id,
            key_id,
            version,
            pkg_type,
            arch,
            apexec_abi,
            kernel_iface_min,
            kernel_iface_max,
            caps_required,
            priority_req,
            deps,
            conflicts,
            replaces,
            scope_hint,
            min_fs_format,
            exec_sha256,
            license,
            channel,
            min_policy_epoch,
        };
        md.validate()?;
        Ok(md)
    }
}

pub(crate) struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    pub fn is_done(&self) -> bool {
        self.pos == self.bytes.len()
    }

    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], ZyrixError> {
        let end = self.pos.checked_add(n).ok_or(ZyrixError::Overflow)?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(ZyrixError::MetadataTruncated)?;
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, ZyrixError> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16, ZyrixError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, ZyrixError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, ZyrixError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    pub(crate) fn package_id(&mut self) -> Result<PackageId, ZyrixError> {
        let len = self.u8()? as usize;
        let raw = self.take(len)?;
        let s = core::str::from_utf8(raw).map_err(|_| ZyrixError::InvalidUtf8)?;
        PackageId::new(s)
    }
}

/// IEEE CRC-32 (bitwise; inputs here are ≤64 KiB metadata records).
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xFFFF_FFFF, data) ^ 0xFFFF_FFFF
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = crc.wrapping_neg() & 1;
            crc = (crc >> 1) ^ (0xEDB8_8320 & (0u32.wrapping_sub(mask)));
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn sample() -> Metadata {
        let mut md = Metadata::new(
            PackageId::new("purple.files").unwrap(),
            [9u8; 32],
            Version::new(2, 1, 0, 3),
        );
        md.caps_required = 0x02;
        md.priority_req = 2;
        md.license = "APPLv3".to_string();
        md.deps.push(Dependency {
            id: PackageId::new("zyrix.lib").unwrap(),
            constraint: VersionConstraint {
                op: ConstraintOp::Ge,
                version: Version::new(1, 0, 0, 0),
            },
            optional: false,
        });
        md.conflicts.push(IdConstraint {
            id: PackageId::new("old.files").unwrap(),
            constraint: VersionConstraint::any(),
        });
        md.replaces
            .push(PackageId::new("purple.files.legacy").unwrap());
        md
    }

    #[test]
    fn roundtrip() {
        let md = sample();
        let bytes = md.encode().unwrap();
        // Deterministic: re-encoding the decoded value is byte-identical.
        let back = Metadata::decode(&bytes).unwrap();
        assert_eq!(back, md);
        assert_eq!(back.encode().unwrap(), bytes);
    }

    #[test]
    fn rejects_corruption_and_truncation() {
        let mut bytes = sample().encode().unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF; // inside CRC-covered region boundary -> crc mismatch or parse fail
        assert!(Metadata::decode(&bytes).is_err());

        let mut bytes = sample().encode().unwrap();
        bytes.truncate(10);
        assert!(Metadata::decode(&bytes).is_err());

        let mut bytes = sample().encode().unwrap();
        bytes[0] = b'X';
        assert!(Metadata::decode(&bytes).is_err());
    }

    #[test]
    fn rejects_unsorted_and_bad_fields() {
        let mut md = sample();
        md.deps.push(Dependency {
            id: PackageId::new("aaa.first").unwrap(),
            constraint: VersionConstraint::any(),
            optional: true,
        });
        assert_eq!(md.validate(), Err(ZyrixError::UnsortedEntries));
        assert!(md.encode().is_err());

        let mut md = sample();
        md.caps_required = 0x8000;
        assert_eq!(md.validate(), Err(ZyrixError::InvalidCapabilities));

        let mut md = sample();
        md.priority_req = 9;
        assert_eq!(md.validate(), Err(ZyrixError::InvalidPriority));
    }

    #[test]
    fn crc32_known_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }
}
