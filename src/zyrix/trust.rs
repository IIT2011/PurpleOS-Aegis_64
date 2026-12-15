//! Typed trust outcomes exchanged between the ZYRIX coordinator and
//! AegisDetect. These types carry decisions; they never make them.
//! Verification itself stays exclusively inside AegisDetect.

/// Boot-scoped identity of the Creator-signed trust-policy snapshot.
/// Runtime reloads (future) increment it; within one boot it is stable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PolicyEpoch(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustResult {
    Verified {
        key_id: [u8; 32],
        caps_ceiling: u32,
        priority_ceiling: u32,
        policy_epoch: PolicyEpoch,
    },
    RejectedSignature,
    UnknownPublisher,
    DigestMismatch,
    PolicyDenied,
    /// Pinned exception class for the preinstalled unsigned user VLC copy.
    /// Visible and labeled; never counts as verified, never generalizable.
    UnsignedException,
    Malformed,
    Unsupported,
    Unavailable,
    Stale,
    /// Reserved: no revocation format exists today; maps to policy-line absence.
    Revoked,
    RestrictedMode,
    MetadataMismatch,
    VersionCollision,
}

impl TrustResult {
    pub fn is_verified(&self) -> bool {
        matches!(self, TrustResult::Verified { .. })
    }

    /// Only `Verified` may proceed toward installation. Unknown,
    /// unavailable, stale, and the unsigned exception never do.
    pub fn allows_install(&self) -> bool {
        self.is_verified()
    }
}

/// Package classification derived from policy + placement, never from
/// claims inside the package itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageClass {
    SystemCore,
    SystemApp,
    UserApp,
    UnsignedException,
    Unknown,
}

impl PackageClass {
    pub fn is_boot_critical(&self) -> bool {
        matches!(self, PackageClass::SystemCore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verified_installs() {
        let ok = TrustResult::Verified {
            key_id: [7u8; 32],
            caps_ceiling: 0x07,
            priority_ceiling: 2,
            policy_epoch: PolicyEpoch(1),
        };
        assert!(ok.allows_install());
        for bad in [
            TrustResult::UnknownPublisher,
            TrustResult::DigestMismatch,
            TrustResult::Stale,
            TrustResult::Revoked,
            TrustResult::UnsignedException,
            TrustResult::RestrictedMode,
        ] {
            assert!(!bad.allows_install());
        }
        assert!(PackageClass::SystemCore.is_boot_critical());
        assert!(!PackageClass::UserApp.is_boot_critical());
    }
}
