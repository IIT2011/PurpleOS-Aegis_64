//! Typed ZYRIX errors. Codes are stable and deterministic so the kernel
//! shell, the Package Center GUI, and host tests report identical results.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZyrixError {
    InvalidPackageId,
    InvalidVersion,
    InvalidConstraint,
    InvalidPriority,
    InvalidCapabilities,
    InvalidLicense,
    MetadataTooLarge,
    MetadataTruncated,
    MetadataBadMagic,
    UnsupportedSchema(u16),
    MetadataCrcMismatch,
    DuplicateEntry,
    UnsortedEntries,
    TrailingBytes,
    InvalidUtf8,
    Overflow,
    Malformed(&'static str),
}

impl ZyrixError {
    pub fn code(self) -> u16 {
        match self {
            ZyrixError::InvalidPackageId => 1,
            ZyrixError::InvalidVersion => 2,
            ZyrixError::InvalidConstraint => 3,
            ZyrixError::InvalidPriority => 4,
            ZyrixError::InvalidCapabilities => 5,
            ZyrixError::InvalidLicense => 6,
            ZyrixError::MetadataTooLarge => 7,
            ZyrixError::MetadataTruncated => 8,
            ZyrixError::MetadataBadMagic => 9,
            ZyrixError::UnsupportedSchema(_) => 10,
            ZyrixError::MetadataCrcMismatch => 11,
            ZyrixError::DuplicateEntry => 12,
            ZyrixError::UnsortedEntries => 13,
            ZyrixError::TrailingBytes => 14,
            ZyrixError::InvalidUtf8 => 15,
            ZyrixError::Overflow => 16,
            ZyrixError::Malformed(_) => 17,
        }
    }
}

impl core::fmt::Display for ZyrixError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ZyrixError::Malformed(msg) => write!(f, "malformed ZYRIX data: {msg}"),
            ZyrixError::UnsupportedSchema(v) => write!(f, "unsupported metadata schema {v}"),
            other => write!(f, "ZYRIX error {}", other.code()),
        }
    }
}
