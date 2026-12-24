//! Version constraints used by dependencies, conflicts, and the resolver.

use super::error::ZyrixError;
use super::identity::Version;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstraintOp {
    Any,
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
}

impl ConstraintOp {
    pub fn to_byte(self) -> u8 {
        match self {
            ConstraintOp::Any => 0,
            ConstraintOp::Eq => 1,
            ConstraintOp::Gt => 2,
            ConstraintOp::Ge => 3,
            ConstraintOp::Lt => 4,
            ConstraintOp::Le => 5,
        }
    }

    pub fn from_byte(byte: u8) -> Result<Self, ZyrixError> {
        match byte {
            0 => Ok(ConstraintOp::Any),
            1 => Ok(ConstraintOp::Eq),
            2 => Ok(ConstraintOp::Gt),
            3 => Ok(ConstraintOp::Ge),
            4 => Ok(ConstraintOp::Lt),
            5 => Ok(ConstraintOp::Le),
            _ => Err(ZyrixError::InvalidConstraint),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VersionConstraint {
    pub op: ConstraintOp,
    pub version: Version,
}

impl VersionConstraint {
    pub const fn any() -> Self {
        Self {
            op: ConstraintOp::Any,
            version: Version::ZERO,
        }
    }

    pub const fn exact(version: Version) -> Self {
        Self {
            op: ConstraintOp::Eq,
            version,
        }
    }

    pub fn matches(&self, candidate: &Version) -> bool {
        match self.op {
            ConstraintOp::Any => true,
            ConstraintOp::Eq => candidate == &self.version,
            ConstraintOp::Gt => candidate > &self.version,
            ConstraintOp::Ge => candidate >= &self.version,
            ConstraintOp::Lt => candidate < &self.version,
            ConstraintOp::Le => candidate <= &self.version,
        }
    }

    pub fn to_bytes(self) -> [u8; 17] {
        let body = self.version.to_bytes();
        let mut out = [0u8; 17];
        out[0] = self.op.to_byte();
        out[1..].copy_from_slice(&body);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ZyrixError> {
        let head = bytes.first().ok_or(ZyrixError::MetadataTruncated)?;
        let body: &[u8; 16] = bytes
            .get(1..17)
            .and_then(|s| s.try_into().ok())
            .ok_or(ZyrixError::MetadataTruncated)?;
        Ok(Self {
            op: ConstraintOp::from_byte(*head)?,
            version: Version::from_bytes(body),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constraint_matches() {
        let v = Version::new(1, 2, 3, 0);
        assert!(VersionConstraint::any().matches(&v));
        assert!(VersionConstraint::exact(v).matches(&v));
        assert!(!VersionConstraint::exact(v).matches(&Version::new(1, 2, 4, 0)));
        let ge = VersionConstraint {
            op: ConstraintOp::Ge,
            version: v,
        };
        assert!(ge.matches(&Version::new(2, 0, 0, 0)));
        assert!(!ge.matches(&Version::new(1, 0, 0, 0)));
        let rt = VersionConstraint::from_bytes(&ge.to_bytes()).unwrap();
        assert_eq!(rt, ge);
        assert!(VersionConstraint::from_bytes(&[9]).is_err());
    }
}
