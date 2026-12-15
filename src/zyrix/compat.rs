//! Compatibility predicates. Publisher declarations in metadata are
//! claims to check against kernel-supplied facts — never proof.

use super::error::ZyrixError;
use super::metadata::{Arch, Metadata};
use super::trust::PolicyEpoch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KernelFacts {
    pub arch: Arch,
    pub apexec_abi: u32,
    /// Current native kernel interface version (e.g. SYS_ABI_VERSION).
    pub kernel_iface: u32,
    /// Mounted PurpleFS format version (4 for ZYRIX-managed storage).
    pub fs_format: u8,
    pub caps_ceiling: u32,
    pub priority_ceiling: u32,
    pub policy_epoch: PolicyEpoch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompatError {
    ArchMismatch,
    ApexecTooNew,
    KernelIfaceOutOfRange,
    FsFormatTooOld { required: u8, found: u8 },
    CapsAboveCeiling,
    PriorityAboveCeiling,
    PolicyEpochTooNew,
}

impl CompatError {
    pub fn code(self) -> u16 {
        match self {
            CompatError::ArchMismatch => 101,
            CompatError::ApexecTooNew => 102,
            CompatError::KernelIfaceOutOfRange => 103,
            CompatError::FsFormatTooOld { .. } => 104,
            CompatError::CapsAboveCeiling => 105,
            CompatError::PriorityAboveCeiling => 106,
            CompatError::PolicyEpochTooNew => 107,
        }
    }
}

impl From<CompatError> for ZyrixError {
    fn from(_: CompatError) -> Self {
        ZyrixError::Malformed("incompatible package")
    }
}

pub fn check(md: &Metadata, facts: &KernelFacts) -> Result<(), CompatError> {
    if md.arch != facts.arch {
        return Err(CompatError::ArchMismatch);
    }
    if md.apexec_abi > facts.apexec_abi {
        return Err(CompatError::ApexecTooNew);
    }
    if facts.kernel_iface < md.kernel_iface_min
        || (md.kernel_iface_max != 0 && facts.kernel_iface > md.kernel_iface_max)
    {
        return Err(CompatError::KernelIfaceOutOfRange);
    }
    if md.min_fs_format > facts.fs_format {
        return Err(CompatError::FsFormatTooOld {
            required: md.min_fs_format,
            found: facts.fs_format,
        });
    }
    if md.caps_required & !facts.caps_ceiling != 0 {
        return Err(CompatError::CapsAboveCeiling);
    }
    if md.priority_req as u32 > facts.priority_ceiling {
        return Err(CompatError::PriorityAboveCeiling);
    }
    if md.min_policy_epoch > facts.policy_epoch.0 {
        return Err(CompatError::PolicyEpochTooNew);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zyrix::identity::{PackageId, Version};
    use crate::zyrix::metadata::Metadata;

    fn facts() -> KernelFacts {
        KernelFacts {
            arch: Arch::X86_64,
            apexec_abi: 2,
            kernel_iface: 0x1100,
            fs_format: 4,
            caps_ceiling: 0x07,
            priority_ceiling: 2,
            policy_epoch: PolicyEpoch(3),
        }
    }

    fn md() -> Metadata {
        Metadata::new(
            PackageId::new("demo.app").unwrap(),
            [1u8; 32],
            Version::new(1, 0, 0, 0),
        )
    }

    #[test]
    fn checks() {
        let f = facts();
        assert!(check(&md(), &f).is_ok());
        let mut m = md();
        m.caps_required = 0x10;
        assert_eq!(check(&m, &f), Err(CompatError::CapsAboveCeiling));
        let mut m = md();
        m.priority_req = 3;
        assert_eq!(check(&m, &f), Err(CompatError::PriorityAboveCeiling));
        let mut m = md();
        m.min_policy_epoch = 99;
        assert_eq!(check(&m, &f), Err(CompatError::PolicyEpochTooNew));
        let mut m = md();
        m.kernel_iface_min = 0x1200;
        assert_eq!(check(&m, &f), Err(CompatError::KernelIfaceOutOfRange));
    }
}
