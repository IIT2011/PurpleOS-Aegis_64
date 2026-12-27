//! Package Center dispatch ABI (syscall `0x111F`).
//!
//! The GUI app and the kernel share this codec. Requests are
//! length-prefixed so the kernel can bound-copy from user memory
//! before parsing. Responses are plain bounded text rendered by the
//! GUI verbatim; status uses the syscall return value.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use super::error::ZyrixError;
use super::identity::{PackageId, Version};
use super::metadata::Cursor;

pub const ABI_VERSION: u16 = 1;
pub const MAX_REQUEST_BYTES: usize = 1024;

pub const OP_HELLO: u16 = 1;
pub const OP_LIST: u16 = 2;
pub const OP_INFO: u16 = 3;
pub const OP_PLAN_INSTALL: u16 = 4;
pub const OP_INSTALL: u16 = 5;
pub const OP_REMOVE: u16 = 6;
pub const OP_UPGRADE: u16 = 7;
pub const OP_UPDATE_CHECK: u16 = 8;
pub const OP_VERIFY: u16 = 9;
pub const OP_REPAIR: u16 = 10;
pub const OP_ROLLBACK_GEN: u16 = 11;
pub const OP_HISTORY: u16 = 12;
pub const OP_STATUS: u16 = 13;
pub const OP_DOCTOR: u16 = 14;
pub const OP_QUARANTINE_LIST: u16 = 15;
pub const OP_REPO_REFRESH: u16 = 16;
pub const OP_REPO_LIST: u16 = 17;
pub const OP_IMPORT_BUNDLE: u16 = 18;
pub const OP_SEARCH: u16 = 19;
pub const OP_APPROVE_SYSTEM: u16 = 20;
pub const OP_SOURCE_LIST: u16 = 21;
pub const OP_SOURCE_TEST: u16 = 22;
pub const OP_SOURCE_APPS: u16 = 23;
pub const OP_SOURCE_INSTALL: u16 = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub op: u16,
    pub pkg_id: Option<PackageId>,
    pub version: Option<Version>,
    /// Generic bounded string operand: import path, search query,
    /// repository URL (add), or transaction id (approve).
    pub text: String,
    pub digest: [u8; 32],
}

impl Request {
    pub fn new(op: u16) -> Self {
        Self {
            op,
            pkg_id: None,
            version: None,
            text: String::new(),
            digest: [0u8; 32],
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, ZyrixError> {
        if self.text.len() > 512 {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut out: Vec<u8> = Vec::new();
        out.try_reserve_exact(128)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        out.extend_from_slice(&ABI_VERSION.to_le_bytes());
        out.extend_from_slice(&self.op.to_le_bytes());
        out.extend_from_slice(&self.text.len().to_le_bytes()[..2]);
        out.extend_from_slice(self.text.as_bytes());
        match &self.pkg_id {
            Some(id) => {
                out.push(1);
                out.push(id.len() as u8);
                out.extend_from_slice(id.as_bytes());
            }
            None => out.push(0),
        }
        match &self.version {
            Some(v) => {
                out.push(1);
                out.extend_from_slice(&v.to_bytes());
            }
            None => out.push(0),
        }
        out.extend_from_slice(&self.digest);
        if out.len() > MAX_REQUEST_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ZyrixError> {
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut cur = Cursor::new(bytes);
        let abi = cur.u16()?;
        if abi != ABI_VERSION {
            return Err(ZyrixError::UnsupportedSchema(abi));
        }
        let op = cur.u16()?;
        let text_len = cur.u16()? as usize;
        if text_len > 512 {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let raw = cur.take(text_len)?;
        let text = core::str::from_utf8(raw)
            .map_err(|_| ZyrixError::InvalidUtf8)?
            .to_owned();
        let pkg_id = match cur.u8()? {
            0 => None,
            1 => Some(cur.package_id()?),
            _ => return Err(ZyrixError::Malformed("abi pkg flag")),
        };
        let version = match cur.u8()? {
            0 => None,
            1 => Some(Version::from_bytes(cur.take(16)?.try_into().map_err(|_| ZyrixError::MetadataTooLarge)?)),
            _ => return Err(ZyrixError::Malformed("abi ver flag")),
        };
        let digest: [u8; 32] = cur.take(32)?.try_into().map_err(|_| ZyrixError::MetadataTooLarge)?;
        if !cur.is_done() {
            return Err(ZyrixError::TrailingBytes);
        }
        Ok(Self {
            op,
            pkg_id,
            version,
            text,
            digest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn roundtrip() {
        let mut req = Request::new(OP_INSTALL);
        req.pkg_id = Some(PackageId::new("demo.app").unwrap());
        req.version = Some(Version::new(1, 2, 3, 4));
        req.text = "/Users/User/demo.apapplication".to_string();
        req.digest = [4u8; 32];
        let bytes = req.encode().unwrap();
        assert_eq!(Request::decode(&bytes).unwrap(), req);
    }

    #[test]
    fn rejects_garbage() {
        assert!(Request::decode(&[0xFF, 0xFF]).is_err());
        let mut bytes = Request::new(OP_STATUS).encode().unwrap();
        bytes.push(9);
        assert!(Request::decode(&bytes).is_err());
    }
}
