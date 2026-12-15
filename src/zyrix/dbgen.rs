//! Package database generation codec (`ZPYDB1`).
//!
//! A generation is the durable installed-state record. Its trailer
//! (CRC-32 + SHA-256) is written last; a generation is valid only if
//! both verify. The kernel adapter additionally verifies that every
//! referenced blob exists with the recorded digest before selecting a
//! generation as active.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use super::error::ZyrixError;
use super::identity::{PackageId, Version};
use super::metadata::{crc32, Cursor};
use super::sha256::sha256;

pub const DB_MAGIC: &[u8; 6] = b"ZPYDB1";
pub const MAX_DB_BYTES: usize = 1024 * 1024;
pub const MAX_ROWS: usize = 256;
pub const MAX_OWNERSHIP: usize = 256;
pub const MAX_HISTORY: usize = 64;
pub const MAX_HWMS: usize = 4;
pub const MAX_PATH: usize = 55;
pub const MAX_REPO_ID: usize = 32;

pub const STATE_INSTALLED: u8 = 0;
pub const STATE_QUARANTINED: u8 = 1;
pub const PROVENANCE_ONLINE: u8 = 0;
pub const PROVENANCE_IMPORTED: u8 = 1;
pub const PROVENANCE_SEEDED: u8 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledRow {
    pub id: PackageId,
    pub version: Version,
    pub key_id: [u8; 32],
    pub sha256: [u8; 32],
    pub size: u32,
    /// `trust::PackageClass` discriminant stored by the adapter.
    pub class: u8,
    pub provenance: u8,
    /// Artifact blob slot (`System/Zyrix/b%07d`); 0 = none (seeded-disabled).
    pub blob_slot: u32,
    /// User app slot (`<home>/A/%08d`); 0 = not user-scoped.
    pub activation_slot: u32,
    pub owner_uid: u16,
    pub owner_gid: u16,
    pub caps: u32,
    pub priority: u8,
    pub state: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnershipRow {
    pub path: String,
    pub owner_id: PackageId,
    pub sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEvent {
    pub seq: u64,
    pub kind: u8,
    pub code: u16,
    pub pkg_id: Option<PackageId>,
    pub detail_hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoHwm {
    pub repo_id: String,
    pub epoch: u64,
    pub index_sha256: [u8; 32],
    /// Live PurpleFS volume generation observed when this HWM was
    /// committed (snapshot-event witness; see kernel coordinator).
    pub fs_generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DbGen {
    pub gen: u64,
    pub prev_gen: u64,
    pub policy_epoch: u64,
    pub fs_generation: u64,
    pub hwms: Vec<RepoHwm>,
    pub rows: Vec<InstalledRow>,
    pub ownership: Vec<OwnershipRow>,
    pub history: Vec<HistoryEvent>,
}

impl DbGen {
    pub fn new(gen: u64, prev_gen: u64, policy_epoch: u64, fs_generation: u64) -> Self {
        Self {
            gen,
            prev_gen,
            policy_epoch,
            fs_generation,
            hwms: Vec::new(),
            rows: Vec::new(),
            ownership: Vec::new(),
            history: Vec::new(),
        }
    }

    pub fn row(&self, id: &PackageId) -> Option<&InstalledRow> {
        self.rows.iter().find(|r| &r.id == id)
    }

    pub fn hwm(&self, repo_id: &str) -> Option<&RepoHwm> {
        self.hwms.iter().find(|h| h.repo_id == repo_id)
    }

    pub fn validate(&self) -> Result<(), ZyrixError> {
        if self.hwms.len() > MAX_HWMS
            || self.rows.len() > MAX_ROWS
            || self.ownership.len() > MAX_OWNERSHIP
            || self.history.len() > MAX_HISTORY
        {
            return Err(ZyrixError::MetadataTooLarge);
        }
        for h in &self.hwms {
            if h.repo_id.len() > MAX_REPO_ID {
                return Err(ZyrixError::Malformed("hwm repo id"));
            }
        }
        for o in &self.ownership {
            if o.path.len() > MAX_PATH || o.path.is_empty() {
                return Err(ZyrixError::Malformed("ownership path"));
            }
        }
        for pair in self.rows.windows(2) {
            if pair[0].id >= pair[1].id {
                if pair[0].id == pair[1].id {
                    return Err(ZyrixError::DuplicateEntry);
                }
                return Err(ZyrixError::UnsortedEntries);
            }
        }
        for pair in self.ownership.windows(2) {
            if pair[0].path >= pair[1].path {
                if pair[0].path == pair[1].path {
                    return Err(ZyrixError::DuplicateEntry);
                }
                return Err(ZyrixError::UnsortedEntries);
            }
        }
        let mut seqs_ok = true;
        for pair in self.history.windows(2) {
            if pair[1].seq <= pair[0].seq {
                seqs_ok = false;
            }
        }
        if !seqs_ok {
            return Err(ZyrixError::UnsortedEntries);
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
            if out.len() > MAX_DB_BYTES {
                return Err(ZyrixError::MetadataTooLarge);
            }
            Ok(())
        };
        let push_id = |out: &mut Vec<u8>, id: &PackageId| -> Result<(), ZyrixError> {
            push(out, &[id.len() as u8])?;
            push(out, id.as_bytes())
        };
        push(&mut out, DB_MAGIC)?;
        push(&mut out, &self.gen.to_le_bytes())?;
        push(&mut out, &self.prev_gen.to_le_bytes())?;
        push(&mut out, &self.policy_epoch.to_le_bytes())?;
        push(&mut out, &self.fs_generation.to_le_bytes())?;
        push(&mut out, &(self.hwms.len() as u32).to_le_bytes())?;
        for h in &self.hwms {
            push(&mut out, &[h.repo_id.len() as u8])?;
            push(&mut out, h.repo_id.as_bytes())?;
            push(&mut out, &h.epoch.to_le_bytes())?;
            push(&mut out, &h.index_sha256)?;
            push(&mut out, &h.fs_generation.to_le_bytes())?;
        }
        push(&mut out, &(self.rows.len() as u32).to_le_bytes())?;
        for r in &self.rows {
            push_id(&mut out, &r.id)?;
            push(&mut out, &r.version.to_bytes())?;
            push(&mut out, &r.key_id)?;
            push(&mut out, &r.sha256)?;
            push(&mut out, &r.size.to_le_bytes())?;
            push(&mut out, &[r.class, r.provenance])?;
            push(&mut out, &r.blob_slot.to_le_bytes())?;
            push(&mut out, &r.activation_slot.to_le_bytes())?;
            push(&mut out, &r.owner_uid.to_le_bytes())?;
            push(&mut out, &r.owner_gid.to_le_bytes())?;
            push(&mut out, &r.caps.to_le_bytes())?;
            push(&mut out, &[r.priority, r.state])?;
        }
        push(&mut out, &(self.ownership.len() as u32).to_le_bytes())?;
        for o in &self.ownership {
            push(&mut out, &[o.path.len() as u8])?;
            push(&mut out, o.path.as_bytes())?;
            push_id(&mut out, &o.owner_id)?;
            push(&mut out, &o.sha256)?;
        }
        push(&mut out, &(self.history.len() as u32).to_le_bytes())?;
        for e in &self.history {
            push(&mut out, &e.seq.to_le_bytes())?;
            push(&mut out, &[e.kind])?;
            push(&mut out, &e.code.to_le_bytes())?;
            match &e.pkg_id {
                Some(id) => {
                    push(&mut out, &[1])?;
                    push_id(&mut out, id)?;
                }
                None => push(&mut out, &[0])?,
            }
            push(&mut out, &e.detail_hash)?;
        }
        if out.len() > MAX_DB_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let crc = crc32(&out);
        let digest = sha256(&out);
        push(&mut out, &crc.to_le_bytes())?;
        push(&mut out, &digest)?;
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ZyrixError> {
        if bytes.len() > MAX_DB_BYTES {
            return Err(ZyrixError::MetadataTooLarge);
        }
        // Trailer: crc32 (4) + sha256 (32), computed over the body.
        if bytes.len() < DB_MAGIC.len() + 36 {
            return Err(ZyrixError::MetadataTruncated);
        }
        let (body, trailer) = bytes.split_at(bytes.len() - 36);
        let stored_crc = u32::from_le_bytes(trailer[0..4].try_into().unwrap());
        if crc32(body) != stored_crc {
            return Err(ZyrixError::MetadataCrcMismatch);
        }
        let stored_sha: [u8; 32] = trailer[4..36].try_into().unwrap();
        if sha256(body) != stored_sha {
            return Err(ZyrixError::MetadataCrcMismatch);
        }
        let mut cur = Cursor::new(body);
        if cur.take(DB_MAGIC.len())? != DB_MAGIC {
            return Err(ZyrixError::MetadataBadMagic);
        }
        let gen = cur.u64()?;
        let prev_gen = cur.u64()?;
        let policy_epoch = cur.u64()?;
        let fs_generation = cur.u64()?;
        let hwm_count = cur.u32()? as usize;
        if hwm_count > MAX_HWMS {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut hwms = Vec::new();
        hwms.try_reserve_exact(hwm_count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..hwm_count {
            let len = cur.u8()? as usize;
            if len > MAX_REPO_ID {
                return Err(ZyrixError::Malformed("hwm repo id"));
            }
            let raw = cur.take(len)?;
            let repo_id = core::str::from_utf8(raw)
                .map_err(|_| ZyrixError::InvalidUtf8)?
                .to_owned();
            let epoch = cur.u64()?;
            let index_sha256: [u8; 32] = cur.take(32)?.try_into().unwrap();
            let hfs = cur.u64()?;
            hwms.push(RepoHwm {
                repo_id,
                epoch,
                index_sha256,
                fs_generation: hfs,
            });
        }
        let row_count = cur.u32()? as usize;
        if row_count > MAX_ROWS {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(row_count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..row_count {
            let id = cur.package_id()?;
            let version = Version::from_bytes(cur.take(16)?.try_into().unwrap());
            let key_id: [u8; 32] = cur.take(32)?.try_into().unwrap();
            let sha: [u8; 32] = cur.take(32)?.try_into().unwrap();
            let size = cur.u32()?;
            let class = cur.u8()?;
            let provenance = cur.u8()?;
            let blob_slot = cur.u32()?;
            let activation_slot = cur.u32()?;
            let owner_uid = cur.u16()?;
            let owner_gid = cur.u16()?;
            let caps = cur.u32()?;
            let priority = cur.u8()?;
            let state = cur.u8()?;
            rows.push(InstalledRow {
                id,
                version,
                key_id,
                sha256: sha,
                size,
                class,
                provenance,
                blob_slot,
                activation_slot,
                owner_uid,
                owner_gid,
                caps,
                priority,
                state,
            });
        }
        let own_count = cur.u32()? as usize;
        if own_count > MAX_OWNERSHIP {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut ownership = Vec::new();
        ownership
            .try_reserve_exact(own_count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..own_count {
            let len = cur.u8()? as usize;
            if len > MAX_PATH {
                return Err(ZyrixError::Malformed("ownership path"));
            }
            let raw = cur.take(len)?;
            let path = core::str::from_utf8(raw)
                .map_err(|_| ZyrixError::InvalidUtf8)?
                .to_owned();
            let owner_id = cur.package_id()?;
            let sha: [u8; 32] = cur.take(32)?.try_into().unwrap();
            ownership.push(OwnershipRow {
                path,
                owner_id,
                sha256: sha,
            });
        }
        let hist_count = cur.u32()? as usize;
        if hist_count > MAX_HISTORY {
            return Err(ZyrixError::MetadataTooLarge);
        }
        let mut history = Vec::new();
        history
            .try_reserve_exact(hist_count)
            .map_err(|_| ZyrixError::MetadataTooLarge)?;
        for _ in 0..hist_count {
            let seq = cur.u64()?;
            let kind = cur.u8()?;
            let code = cur.u16()?;
            let pkg_id = match cur.u8()? {
                0 => None,
                1 => Some(cur.package_id()?),
                _ => return Err(ZyrixError::Malformed("history pkg flag")),
            };
            let detail_hash: [u8; 32] = cur.take(32)?.try_into().unwrap();
            history.push(HistoryEvent {
                seq,
                kind,
                code,
                pkg_id,
                detail_hash,
            });
        }
        if !cur.is_done() {
            return Err(ZyrixError::TrailingBytes);
        }
        let db = Self {
            gen,
            prev_gen,
            policy_epoch,
            fs_generation,
            hwms,
            rows,
            ownership,
            history,
        };
        db.validate()?;
        Ok(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    fn sample() -> DbGen {
        let mut db = DbGen::new(7, 6, 1, 42);
        db.hwms.push(RepoHwm {
            repo_id: "official".to_string(),
            epoch: 10,
            index_sha256: [3u8; 32],
            fs_generation: 41,
        });
        db.rows.push(InstalledRow {
            id: PackageId::new("demo.app").unwrap(),
            version: Version::new(1, 0, 0, 0),
            key_id: [5u8; 32],
            sha256: [9u8; 32],
            size: 4096,
            class: 2,
            provenance: PROVENANCE_ONLINE,
            blob_slot: 12,
            activation_slot: 3,
            owner_uid: 1000,
            owner_gid: 1000,
            caps: 2,
            priority: 2,
            state: STATE_INSTALLED,
        });
        db.ownership.push(OwnershipRow {
            path: "Users/User/A/00000003.apapplication".to_string(),
            owner_id: PackageId::new("demo.app").unwrap(),
            sha256: [9u8; 32],
        });
        db.history.push(HistoryEvent {
            seq: 1,
            kind: 1,
            code: 0,
            pkg_id: Some(PackageId::new("demo.app").unwrap()),
            detail_hash: [1u8; 32],
        });
        db
    }

    #[test]
    fn roundtrip() {
        let db = sample();
        let bytes = db.encode().unwrap();
        let back = DbGen::decode(&bytes).unwrap();
        assert_eq!(back, db);
        assert_eq!(back.encode().unwrap(), bytes);
        assert!(back.row(&PackageId::new("demo.app").unwrap()).is_some());
        assert_eq!(back.hwm("official").unwrap().epoch, 10);
    }

    #[test]
    fn rejects_tamper() {
        let mut bytes = sample().encode().unwrap();
        let n = bytes.len();
        bytes[n - 40] ^= 1;
        assert!(DbGen::decode(&bytes).is_err());
        bytes = sample().encode().unwrap();
        bytes.truncate(20);
        assert!(DbGen::decode(&bytes).is_err());
    }

    #[test]
    fn empty_gen_roundtrip() {
        let db = DbGen::new(0, 0, 0, 1);
        let bytes = db.encode().unwrap();
        assert_eq!(DbGen::decode(&bytes).unwrap(), db);
        let _ = vec![1u8];
    }
}
