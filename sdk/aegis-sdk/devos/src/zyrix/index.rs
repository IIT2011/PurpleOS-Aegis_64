//! Signed online repository index codec (`ZIDX1`).
//!
//! The index authenticates *metadata*: entries carry each package's
//! full ZMET metadata plus artifact digest/size. Signature verification
//! happens in AegisDetect (kernel adapter passes bytes there); this
//! module only encodes/decodes and checks canonical form.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use super::error::ZyrixError;
use super::identity::Version;
use super::metadata::{crc32, Cursor, Metadata};

pub const INDEX_MAGIC: &[u8; 5] = b"ZIDX1";
pub const MAX_INDEX_BYTES: usize = 1024 * 1024;
pub const MAX_INDEX_ENTRIES: usize = 4096;
pub const MAX_REPO_ID: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexHeader {
    pub repo_id: String,
    pub epoch: u64,
    pub issued_unix: u64,
    pub not_after_unix: u64,
    pub min_policy_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    pub sha256: [u8; 32],
    pub size: u32,
    pub meta: Metadata,
}

impl IndexEntry {
    pub fn id(&self) -> super::identity::PackageId {
        self.meta.pkg_id
    }
    pub fn version(&self) -> Version {
        self.meta.version
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoIndex {
    pub header: IndexHeader,
    pub entries: Vec<IndexEntry>,
}

fn entry_cmp(a: &IndexEntry, b: &IndexEntry) -> core::cmp::Ordering {
    a.meta
        .pkg_id
        .cmp(&b.meta.pkg_id)
        .then_with(|| b.meta.version.cmp(&a.meta.version))
        .then_with(|| a.sha256.cmp(&b.sha256))
}

impl RepoIndex {
    pub fn validate(&self) -> Result<(), ZyrixError> {
        if self.header.repo_id.len() > MAX_REPO_ID
            || self
                .header
                .repo_id
                .bytes()
                .any(|b| !(0x21..=0x7E).contains(&b))
        {
            return Err(ZyrixError::Malformed("repo id"));
        }
        if self.entries.len() > MAX_INDEX_ENTRIES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        for pair in self.entries.windows(2) {
            if entry_cmp(&pair[0], &pair[1]) != core::cmp::Ordering::Less {
                if entry_cmp(&pair[0], &pair[1]) == core::cmp::Ordering::Equal {
                    return Err(ZyrixError::DuplicateEntry);
                }
                return Err(ZyrixError::UnsortedEntries);
            }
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
            if out.len() > MAX_INDEX_BYTES {
                return Err(ZyrixError::MetadataTooLarge);
            }
            Ok(())
        };
        push(&mut out, INDEX_MAGIC)?;
        push(&mut out, &self.header.epoch.to_le_bytes())?;
        push(&mut out, &self.header.issued_unix.to_le_bytes())?;
        push(&mut out, &self.header.not_after_unix.to_le_bytes())?;
        push(&mut out, &self.header.min_policy_epoch.to_le_bytes())?;
        push(&mut out, &[self.header.repo_id.len() as u8])?;
        push(&mut out, self.header.repo_id.as_bytes())?;
        push(&mut out, &(self.entries.len() as u32).to_le_bytes())?;
        for e in &self.entries {
            let meta_bytes = e.meta.encode()?;
            push(&mut out, &e.sha256)?;
            push(&mut out, &e.size.to_le_bytes())?;
            push(&mut out, &(meta_bytes.len() as u32).to_le_bytes())?;
            push(&mut out, &meta_bytes)?;
        }
        if out.len() > MAX_INDEX_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ZyrixError> {
        if bytes.len() > MAX_INDEX_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        if bytes.len() < INDEX_MAGIC.len() + 4 {
            return Err(ZyrixError::MetadataTruncated);
        }
        let (body, crc_bytes) = bytes.split_at(bytes.len() - 4);
        let stored = u32::from_le_bytes(crc_bytes.try_into().unwrap());
        if crc32(body) != stored {
            return Err(ZyrixError::MetadataCrcMismatch);
        }
        let mut cur = Cursor::new(body);
        if cur.take(INDEX_MAGIC.len())? != INDEX_MAGIC {
            return Err(ZyrixError::MetadataBadMagic);
        }
        let epoch = cur.u64()?;
        let issued_unix = cur.u64()?;
        let not_after_unix = cur.u64()?;
        let min_policy_epoch = cur.u64()?;
        let repo_len = cur.u8()? as usize;
        if repo_len > MAX_REPO_ID {
            return Err(ZyrixError::Malformed("repo id too long"));
        }
        let repo_raw = cur.take(repo_len)?;
        let repo_id = core::str::from_utf8(repo_raw)
            .map_err(|_| ZyrixError::InvalidUtf8)?
            .to_owned();
        let count = cur.u32()? as usize;
        if count > MAX_INDEX_ENTRIES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..count {
            let sha256: [u8; 32] = cur.take(32)?.try_into().unwrap();
            let size = cur.u32()?;
            let meta_len = cur.u32()? as usize;
            if meta_len > super::metadata::MAX_METADATA_BYTES {
                return Err(ZyrixError::MetadataTooLarge);
            }
            let meta_bytes = cur.take(meta_len)?;
            let meta = Metadata::decode(meta_bytes)?;
            entries.push(IndexEntry { sha256, size, meta });
        }
        if !cur.is_done() {
            return Err(ZyrixError::TrailingBytes);
        }
        let index = Self {
            header: IndexHeader {
                repo_id,
                epoch,
                issued_unix,
                not_after_unix,
                min_policy_epoch,
            },
            entries,
        };
        index.validate()?;
        Ok(index)
    }

    pub fn find<'a>(
        &'a self,
        id: &'a super::identity::PackageId,
    ) -> impl Iterator<Item = &'a IndexEntry> + 'a {
        self.entries.iter().filter(move |e| &e.meta.pkg_id == id)
    }

    /// Freshness acceptance against a persistent high-water mark.
    pub fn accepts_epoch(
        &self,
        hwm: u64,
        hwm_index_sha256: Option<&[u8; 32]>,
        index_sha256: &[u8; 32],
    ) -> bool {
        self.header.epoch > hwm
            || (self.header.epoch == hwm
                && hwm_index_sha256.map(|h| h == index_sha256).unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zyrix::identity::PackageId;
    use alloc::string::ToString;

    fn sample() -> RepoIndex {
        let meta = Metadata::new(
            PackageId::new("demo.app").unwrap(),
            [5u8; 32],
            Version::new(1, 2, 3, 0),
        );
        RepoIndex {
            header: IndexHeader {
                repo_id: "official".to_string(),
                epoch: 42,
                issued_unix: 1_700_000_000,
                not_after_unix: 1_800_000_000,
                min_policy_epoch: 1,
            },
            entries: vec![IndexEntry {
                sha256: [9u8; 32],
                size: 12345,
                meta,
            }],
        }
    }

    #[test]
    fn roundtrip_and_epoch() {
        let idx = sample();
        let bytes = idx.encode().unwrap();
        let back = RepoIndex::decode(&bytes).unwrap();
        assert_eq!(back, idx);
        assert_eq!(back.encode().unwrap(), bytes);
        let sha = super::super::sha256::sha256(&bytes);
        assert!(back.accepts_epoch(41, None, &sha));
        assert!(back.accepts_epoch(42, Some(&sha), &sha));
        assert!(!back.accepts_epoch(43, None, &sha));
        assert!(!back.accepts_epoch(42, Some(&[0u8; 32]), &sha));
    }

    #[test]
    fn rejects_corrupt() {
        let mut bytes = sample().encode().unwrap();
        let n = bytes.len();
        bytes[n - 6] ^= 1;
        assert!(RepoIndex::decode(&bytes).is_err());
    }
}
