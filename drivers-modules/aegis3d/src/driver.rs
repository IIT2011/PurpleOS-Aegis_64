//! Driver lifecycle, registry and the boundary between Aegis3D and APDRV.

use crate::capability::Capabilities;

pub const AEGIS3D_DRIVER_ABI_MAJOR: u16 = 1;
pub const AEGIS3D_DRIVER_ABI_MINOR: u16 = 0;
pub const AEGIS3D_DRIVER_MAGIC: u32 = 0x4133_4456; // "A3DV"
pub const MAX_DRIVERS: usize = 16;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u16)]
pub enum BackendKind {
    #[default]
    None = 0,
    Software = 1,
    VirtioGpu2d = 2,
    VirtioGpuVirgl = 3,
    Intel = 4,
    Adreno = 5,
    Amd = 6,
}

impl BackendKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Software => "software",
            Self::VirtioGpu2d => "virtio-gpu-2d",
            Self::VirtioGpuVirgl => "virtio-gpu-virgl",
            Self::Intel => "intel",
            Self::Adreno => "adreno",
            Self::Amd => "amd",
        }
    }

    pub const fn is_hardware(self) -> bool {
        matches!(
            self,
            Self::VirtioGpu2d | Self::VirtioGpuVirgl | Self::Intel | Self::Adreno | Self::Amd
        )
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DriverState {
    Empty = 0,
    Registered = 1,
    Initializing = 2,
    Ready = 3,
    Failed = 4,
    Quarantined = 5,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct DriverDescriptor {
    pub magic: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_id: u16,
    pub generation: u16,
    pub backend: BackendKind,
    pub declared_features: u64,
    pub name: &'static str,
}

impl DriverDescriptor {
    pub const fn new(
        name: &'static str,
        backend: BackendKind,
        vendor_id: u16,
        device_id: u16,
        generation: u16,
    ) -> Self {
        Self {
            magic: AEGIS3D_DRIVER_MAGIC,
            abi_major: AEGIS3D_DRIVER_ABI_MAJOR,
            abi_minor: AEGIS3D_DRIVER_ABI_MINOR,
            vendor_id,
            device_id,
            class_id: 0x0300,
            generation,
            backend,
            declared_features: 0,
            name,
        }
    }

    pub fn validate(&self) -> Result<(), DriverError> {
        if self.magic != AEGIS3D_DRIVER_MAGIC {
            return Err(DriverError::BadMagic);
        }
        if self.abi_major != AEGIS3D_DRIVER_ABI_MAJOR {
            return Err(DriverError::IncompatibleAbi);
        }
        if self.name.is_empty() {
            return Err(DriverError::InvalidDescriptor);
        }
        if self.backend == BackendKind::None {
            return Err(DriverError::InvalidDescriptor);
        }
        Ok(())
    }

    /// Exact matches win; vendor-only matches are next; a wildcard is last.
    pub const fn match_score(&self, vendor_id: u16, device_id: u16) -> u8 {
        if self.vendor_id == vendor_id && self.device_id == device_id {
            3
        } else if self.vendor_id == vendor_id && self.device_id == 0xffff {
            2
        } else if self.vendor_id == 0xffff {
            1
        } else {
            0
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DriverError {
    BadMagic,
    IncompatibleAbi,
    InvalidDescriptor,
    InvalidState,
    Duplicate,
    Full,
    NotFound,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RegisteredDriver {
    pub descriptor: DriverDescriptor,
    pub state: DriverState,
    pub capabilities: Capabilities,
    pub init_result: i32,
}

pub struct DriverRegistry {
    entries: [Option<RegisteredDriver>; MAX_DRIVERS],
    count: usize,
}

impl DriverRegistry {
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_DRIVERS],
            count: 0,
        }
    }

    pub fn register(
        &mut self,
        descriptor: DriverDescriptor,
        capabilities: Capabilities,
    ) -> Result<(), DriverError> {
        descriptor.validate()?;
        if self.entries.iter().flatten().any(|e| {
            e.descriptor.backend == descriptor.backend && e.descriptor.name == descriptor.name
        }) {
            return Err(DriverError::Duplicate);
        }
        if capabilities.identity.vendor_id != descriptor.vendor_id && descriptor.vendor_id != 0xffff
        {
            return Err(DriverError::InvalidDescriptor);
        }
        let slot = self
            .entries
            .iter()
            .position(|e| e.is_none())
            .ok_or(DriverError::Full)?;
        self.entries[slot] = Some(RegisteredDriver {
            descriptor,
            state: DriverState::Registered,
            capabilities,
            init_result: 0,
        });
        self.count += 1;
        Ok(())
    }

    pub fn mark_ready(&mut self, backend: BackendKind) -> Result<(), DriverError> {
        let entry = self
            .entries
            .iter_mut()
            .flatten()
            .find(|e| e.descriptor.backend == backend)
            .ok_or(DriverError::NotFound)?;
        // A failed or quarantined driver must be re-registered (or explicitly
        // recovered) before it can become ready again.
        if matches!(
            entry.state,
            DriverState::Failed | DriverState::Quarantined
        ) {
            return Err(DriverError::InvalidState);
        }
        entry.state = DriverState::Ready;
        entry.init_result = 0;
        Ok(())
    }

    pub fn mark_failed(&mut self, backend: BackendKind, error: i32) -> Result<(), DriverError> {
        let entry = self
            .entries
            .iter_mut()
            .flatten()
            .find(|e| e.descriptor.backend == backend)
            .ok_or(DriverError::NotFound)?;
        entry.state = DriverState::Failed;
        entry.init_result = error;
        Ok(())
    }

    pub fn match_device(&self, vendor_id: u16, device_id: u16) -> Option<RegisteredDriver> {
        let mut best: Option<(u8, RegisteredDriver)> = None;
        for entry in self.entries.iter().flatten() {
            if matches!(
                entry.state,
                DriverState::Failed | DriverState::Quarantined
            ) {
                continue;
            }
            let score = entry.descriptor.match_score(vendor_id, device_id);
            if score != 0 && best.is_none_or(|(best_score, _)| score > best_score) {
                best = Some((score, *entry));
            }
        }
        best.map(|(_, entry)| entry)
    }

    pub fn get(&self, backend: BackendKind) -> Option<RegisteredDriver> {
        self.entries
            .iter()
            .flatten()
            .find(|e| e.descriptor.backend == backend)
            .copied()
    }

    pub const fn count(&self) -> usize {
        self.count
    }

    /// Remove a driver and report whether its backend may still be used.
    /// Queues owned by the backend must be fenced before this is called.
    pub fn unregister(&mut self, backend: BackendKind) -> Result<(), DriverError> {
        let slot = self
            .entries
            .iter()
            .position(|e| e.is_some_and(|e| e.descriptor.backend == backend))
            .ok_or(DriverError::NotFound)?;
        self.entries[slot] = None;
        self.count = self.count.saturating_sub(1);
        Ok(())
    }
}

impl Default for DriverRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// What a backend has actually achieved.  `Hardware3d` is never inferred from
/// a PCI match or from 2D scanout.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum AccelerationLevel {
    #[default]
    None = 0,
    SoftwareRaster = 1,
    Gpu2d = 2,
    Gpu3d = 3,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BackendStatus {
    pub kind: BackendKind,
    pub level: AccelerationLevel,
    pub initialized: bool,
    pub capabilities: Capabilities,
    pub reason: &'static str,
}

impl BackendStatus {
    pub const fn software(capabilities: Capabilities) -> Self {
        Self {
            kind: BackendKind::Software,
            level: AccelerationLevel::SoftwareRaster,
            initialized: true,
            capabilities,
            reason: "CPU reference rasterizer",
        }
    }

    pub const fn unavailable(
        kind: BackendKind,
        capabilities: Capabilities,
        reason: &'static str,
    ) -> Self {
        Self {
            kind,
            level: AccelerationLevel::None,
            initialized: false,
            capabilities,
            reason,
        }
    }

    pub const fn hardware_accelerated(&self) -> bool {
        matches!(
            self.level,
            AccelerationLevel::Gpu2d | AccelerationLevel::Gpu3d
        ) && self.initialized
    }

    pub const fn level_name(&self) -> &'static str {
        match self.level {
            AccelerationLevel::None => "none",
            AccelerationLevel::SoftwareRaster => "software",
            AccelerationLevel::Gpu2d => "gpu-2d",
            AccelerationLevel::Gpu3d => "gpu-3d",
        }
    }
}

/// APDRV-facing operations.  The kernel owns authentication and the device
/// handle; a driver never receives unrestricted Ring-3 pointers.
#[repr(C)]
pub struct Aegis3dDriverOps {
    pub abi_major: u16,
    pub abi_minor: u16,
    pub magic: u32,
    pub probe: unsafe extern "C" fn(device: u32, out: *mut Capabilities) -> i32,
    pub init: unsafe extern "C" fn(device: u32) -> i32,
    pub submit: unsafe extern "C" fn(
        device: u32,
        commands: *const crate::command::Command,
        count: u32,
        fence: *mut u32,
    ) -> i32,
    pub wait: unsafe extern "C" fn(device: u32, fence: u32, timeout_ticks: u64) -> i32,
    pub recover: unsafe extern "C" fn(device: u32) -> i32,
    pub fini: unsafe extern "C" fn(device: u32) -> i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::DeviceIdentity;

    fn caps(vendor: u16, device: u16) -> Capabilities {
        Capabilities::unverified(DeviceIdentity::new(vendor, device, 0))
    }

    fn registry() -> DriverRegistry {
        let mut r = DriverRegistry::new();
        r.register(
            DriverDescriptor::new("intel", BackendKind::Intel, 0x8086, 0x46a6, 12),
            caps(0x8086, 0x46a6),
        )
        .unwrap();
        r.register(
            DriverDescriptor::new("virtio", BackendKind::VirtioGpu2d, 0x1af4, 0x1050, 1),
            caps(0x1af4, 0x1050),
        )
        .unwrap();
        r
    }

    #[test]
    fn exact_match_beats_wildcard() {
        let mut r = registry();
        r.register(
            DriverDescriptor::new("intel-wide", BackendKind::Software, 0x8086, 0xffff, 0),
            caps(0x8086, 0x46a6),
        )
        .unwrap();
        assert_eq!(
            r.match_device(0x8086, 0x46a6).unwrap().descriptor.name,
            "intel"
        );
        assert_eq!(
            r.match_device(0x8086, 0x1234).unwrap().descriptor.name,
            "intel-wide"
        );
        assert!(r.match_device(0x1002, 0x1234).is_none());
    }

    #[test]
    fn bad_abi_and_duplicates_are_rejected() {
        let mut r = registry();
        let mut d = DriverDescriptor::new("bad", BackendKind::Adreno, 0x5143, 0x0602, 6);
        d.abi_major = 99;
        assert_eq!(
            r.register(d, caps(0x5143, 0x0602)),
            Err(DriverError::IncompatibleAbi)
        );
        let d = DriverDescriptor::new("intel", BackendKind::Intel, 0x8086, 0x46a6, 12);
        assert_eq!(
            r.register(d, caps(0x8086, 0x46a6)),
            Err(DriverError::Duplicate)
        );
    }

    #[test]
    fn lifecycle_requires_explicit_success() {
        let mut r = registry();
        assert_eq!(
            r.mark_ready(BackendKind::Adreno),
            Err(DriverError::NotFound)
        );
        r.mark_ready(BackendKind::Intel).unwrap();
        assert_eq!(r.get(BackendKind::Intel).unwrap().state, DriverState::Ready);
        r.mark_failed(BackendKind::VirtioGpu2d, -5).unwrap();
        assert_eq!(
            r.get(BackendKind::VirtioGpu2d).unwrap().state,
            DriverState::Failed
        );
        r.unregister(BackendKind::Intel).unwrap();
        assert_eq!(r.count(), 1);
    }

    #[test]
    fn discovery_never_means_hardware_3d() {
        let status = BackendStatus {
            kind: BackendKind::Intel,
            level: AccelerationLevel::None,
            initialized: true,
            capabilities: caps(0x8086, 0x1912),
            reason: "device present; no verified queue",
        };
        assert!(!status.hardware_accelerated());
        let software = BackendStatus::software(Capabilities::software());
        assert!(!software.hardware_accelerated());
        assert_eq!(software.level_name(), "software");
    }
}
