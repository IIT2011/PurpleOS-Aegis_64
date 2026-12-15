//! Canonical package identity and version types.
//!
//! `PackageId` mirrors the bundle-id rules enforced by the kernel today
//! (`apapplication::valid_id`): dot-separated, non-empty segments of
//! lowercase ASCII letters/digits. The length cap derives from the
//! PurpleFS 55-byte path limit minus `System/Applications/` (20) and
//! `.apapplication` (13), matching `app_runtime::MAX_ID`.

use super::error::ZyrixError;

pub const MAX_PACKAGE_ID: usize = 22;

pub fn valid_package_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_PACKAGE_ID
        && id.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageId {
    buf: [u8; MAX_PACKAGE_ID],
    len: u8,
}

impl PackageId {
    pub fn new(id: &str) -> Result<Self, ZyrixError> {
        if id.len() > MAX_PACKAGE_ID {
            return Err(ZyrixError::InvalidPackageId);
        }
        if !valid_package_id(id) {
            return Err(ZyrixError::InvalidPackageId);
        }
        let mut buf = [0u8; MAX_PACKAGE_ID];
        buf[..id.len()].copy_from_slice(id.as_bytes());
        Ok(Self {
            buf,
            len: id.len() as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }
}

impl core::str::FromStr for PackageId {
    type Err = ZyrixError;

    fn from_str(s: &str) -> Result<Self, ZyrixError> {
        Self::new(s)
    }
}

impl core::fmt::Display for PackageId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured package version with a total order: major, minor, patch, build.
/// The free-text bundle version field remains display-only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub build: u32,
}

impl Version {
    pub const ZERO: Self = Self {
        major: 0,
        minor: 0,
        patch: 0,
        build: 0,
    };

    pub const fn new(major: u32, minor: u32, patch: u32, build: u32) -> Self {
        Self {
            major,
            minor,
            patch,
            build,
        }
    }

    pub fn parse(text: &str) -> Result<Self, ZyrixError> {
        let (core, build) = match text.split_once('+') {
            Some((core, build)) => {
                if build.contains('+') || build.is_empty() {
                    return Err(ZyrixError::InvalidVersion);
                }
                let build = build
                    .parse::<u32>()
                    .map_err(|_| ZyrixError::InvalidVersion)?;
                (core, build)
            }
            None => (text, 0),
        };
        let mut parts = [0u32; 3];
        let mut count = 0usize;
        for part in core.split('.') {
            if count >= 3 || part.is_empty() {
                return Err(ZyrixError::InvalidVersion);
            }
            parts[count] = part
                .parse::<u32>()
                .map_err(|_| ZyrixError::InvalidVersion)?;
            count += 1;
        }
        if count == 0 {
            return Err(ZyrixError::InvalidVersion);
        }
        Ok(Self {
            major: parts[0],
            minor: parts[1],
            patch: parts[2],
            build,
        })
    }

    pub fn to_bytes(self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&self.major.to_le_bytes());
        out[4..8].copy_from_slice(&self.minor.to_le_bytes());
        out[8..12].copy_from_slice(&self.patch.to_le_bytes());
        out[12..16].copy_from_slice(&self.build.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8; 16]) -> Self {
        let word = |off: usize| u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        Self {
            major: word(0),
            minor: word(4),
            patch: word(8),
            build: word(12),
        }
    }
}

impl core::fmt::Display for Version {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.build != 0 {
            write!(
                f,
                "{}.{}.{}+{}",
                self.major, self.minor, self.patch, self.build
            )
        } else {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_ids() {
        assert!(valid_package_id("terminal"));
        assert!(valid_package_id("purple.files"));
        assert!(valid_package_id("a1.b2"));
        assert!(!valid_package_id(""));
        assert!(!valid_package_id("Purple.Files"));
        assert!(!valid_package_id("a..b"));
        assert!(!valid_package_id("-bad"));
        assert!(!valid_package_id("toolongtoolongtoolongxx"));
    }

    #[test]
    fn package_id_roundtrip() {
        let id = PackageId::new("purple.settings").unwrap();
        assert_eq!(id.as_str(), "purple.settings");
        assert_eq!(id.len(), 15);
        assert!(PackageId::new("BAD").is_err());
    }

    #[test]
    fn version_order_and_parse() {
        let a = Version::parse("1.2.3").unwrap();
        let b = Version::parse("1.2.3+4").unwrap();
        let c = Version::parse("1.10.0").unwrap();
        assert!(a < b && b < c);
        assert_eq!(a.to_string(), "1.2.3");
        assert_eq!(b.to_string(), "1.2.3+4");
        assert_eq!(Version::from_bytes(&b.to_bytes()), b);
        assert!(Version::parse("1..2").is_err());
        assert!(Version::parse("4294967296.0.0").is_err());
        assert!(Version::parse("1.2.3+bogus").is_err());
        assert!(Version::parse("").is_err());
    }
}
