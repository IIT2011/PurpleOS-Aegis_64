//! Transactional OS Update Verification & System Recovery Diagnostics.
//!
//! Validates update payloads with SHA-256 before staging/committing, supports
//! clean rollback, and inspects AegisFS and trust-manifest health for recovery.

use crate::sync::Spinlock;

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle = 0,
    Staged = 1,
    Verified = 2,
    Committed = 3,
    RolledBack = 4,
}

#[derive(Copy, Clone, Debug)]
pub struct UpdateStatus {
    pub state: UpdateState,
    pub version: [u8; 16],
    pub version_len: u8,
    pub payload_bytes: usize,
    pub digest: [u8; 32],
    pub rsa_verified: bool,
}

impl UpdateStatus {
    pub const EMPTY: Self = Self {
        state: UpdateState::Idle,
        version: [0; 16],
        version_len: 0,
        payload_bytes: 0,
        digest: [0; 32],
        rsa_verified: false,
    };

    pub fn version_str(&self) -> &str {
        let len = (self.version_len as usize).min(self.version.len());
        core::str::from_utf8(&self.version[..len]).unwrap_or("none")
    }
}

static UPDATER: Spinlock<UpdateStatus> = Spinlock::new(UpdateStatus::EMPTY);

pub fn status() -> UpdateStatus {
    *UPDATER.lock()
}

pub fn stage_and_verify(
    version: &str,
    payload: &[u8],
    expected_sha256: &[u8; 32],
) -> Result<(), &'static str> {
    let vb = version.as_bytes();
    if vb.is_empty() || vb.len() > 16 || payload.is_empty() {
        return Err("Invalid update version or empty payload");
    }
    let actual = crate::crypto::sha256::hash(payload);
    let mut diff = 0u8;
    for (a, b) in actual.iter().zip(expected_sha256.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err("Update payload SHA-256 verification failed");
    }
    let mut st = UPDATER.lock();
    st.state = UpdateState::Verified;
    st.version.fill(0);
    st.version[..vb.len()].copy_from_slice(vb);
    st.version_len = vb.len() as u8;
    st.payload_bytes = payload.len();
    st.digest = actual;
    st.rsa_verified = false;
    Ok(())
}

/// Cryptographically authenticates an update payload against the Creator
/// RSA-2048 PKCS#1 v1.5 root of trust (`CREATOR_RSA_MODULUS`).
pub fn stage_and_verify_signed(
    version: &str,
    payload: &[u8],
    rsa_sig: &[u8; crate::crypto::rsa::RSA_2048_BYTES],
) -> Result<(), &'static str> {
    let vb = version.as_bytes();
    if vb.is_empty() || vb.len() > 16 || payload.is_empty() {
        return Err("Invalid update version or empty payload");
    }
    if !crate::crypto::rsa::verify_rsa_2048_pkcs1_v15(
        &crate::crypto::creator::CREATOR_RSA_MODULUS,
        payload,
        rsa_sig,
    ) {
        return Err("Update payload RSA-2048 signature verification failed");
    }
    let actual = crate::crypto::sha256::hash(payload);
    let mut st = UPDATER.lock();
    st.state = UpdateState::Verified;
    st.version.fill(0);
    st.version[..vb.len()].copy_from_slice(vb);
    st.version_len = vb.len() as u8;
    st.payload_bytes = payload.len();
    st.digest = actual;
    st.rsa_verified = true;
    Ok(())
}

fn persist_state(st: &UpdateStatus) -> Result<(), &'static str> {
    let mut buf = [0u8; 55];
    buf[0..4].copy_from_slice(b"PUP1");
    buf[4] = st.state as u8;
    buf[5] = if st.rsa_verified { 1 } else { 0 };
    buf[6] = st.version_len;
    buf[7..23].copy_from_slice(&st.version);
    buf[23..55].copy_from_slice(&st.digest);
    crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        if fs.lookup("System/Update").is_none() {
            fs.mkdir("System/Update")?;
        }
        if fs.lookup("System/Update/state.dat").is_none() {
            fs.touch("System/Update/state.dat")?;
        }
        let written = fs.write_file("System/Update/state.dat", &buf)?;
        if written != buf.len() {
            return Err("Incomplete update state write");
        }
        fs.sync()?;
        Ok(())
    })
    .ok_or("System filesystem unavailable")?
}

pub fn commit() -> Result<(), &'static str> {
    let snap = {
        let mut st = UPDATER.lock();
        if st.state != UpdateState::Verified {
            return Err("No verified update staged for commit");
        }
        // A hash-only stage (`stage_and_verify`) proves integrity, not
        // authenticity. OS updates must carry a verified Creator RSA
        // signature before they may be committed.
        if !st.rsa_verified {
            return Err("OS updates require an RSA-verified payload");
        }
        st.state = UpdateState::Committed;
        *st
    };
    if let Err(error) = persist_state(&snap) {
        let mut st = UPDATER.lock();
        if st.state == UpdateState::Committed {
            st.state = UpdateState::Verified;
        }
        return Err(error);
    }
    Ok(())
}

pub fn rollback() -> Result<(), &'static str> {
    let (previous, snap) = {
        let mut st = UPDATER.lock();
        if !matches!(
            st.state,
            UpdateState::Staged | UpdateState::Verified | UpdateState::Committed
        ) {
            return Err("No active update transaction to roll back");
        }
        let previous = *st;
        st.state = UpdateState::RolledBack;
        st.payload_bytes = 0;
        st.digest = [0; 32];
        st.rsa_verified = false;
        (previous, *st)
    };
    if let Err(error) = persist_state(&snap) {
        let mut st = UPDATER.lock();
        if st.state == UpdateState::RolledBack {
            *st = previous;
        }
        return Err(error);
    }
    Ok(())
}

#[derive(Copy, Clone, Debug)]
pub struct RecoveryReport {
    pub fs_mounted: bool,
    pub fs_writable: bool,
    pub cmd_db_present: bool,
    pub trust_policy_present: bool,
    pub update_state: UpdateState,
}

pub fn recovery_check() -> RecoveryReport {
    let fs_mounted = crate::kernel::storage::is_mounted();
    let fs_writable = crate::kernel::storage::is_read_write();
    let cmd_db_present = crate::kernel::storage::with_fs(|fs| {
        fs.lookup("System/CLI/cmd.dtbase").is_some()
    })
    .unwrap_or(false);
    let trust_policy_present = crate::kernel::storage::with_fs(|fs| {
        fs.lookup("System/Applications/trust.policy").is_some()
    })
    .unwrap_or(false);
    RecoveryReport {
        fs_mounted,
        fs_writable,
        cmd_db_present,
        trust_policy_present,
        update_state: status().state,
    }
}
